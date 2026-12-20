use security_framework::passwords::{get_generic_password, set_generic_password};
use serde_json::{Value, json};
use std::time::Duration;
pub const ID: &str = "cn.xiaofuge.ai";
use crate::connection::{Profile, local};
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Usage {
    pub prompt: u64,
    pub completion: u64,
}
// Rough token estimate used only when a gateway omits the usage block:
// CJK characters are about one token each, other bytes about a quarter.
pub fn estimate_tokens(text: &str) -> u64 {
    let mut units = 0.0_f64;
    for c in text.chars() {
        units += if c.is_ascii() { 0.25 } else { 1.0 };
    }
    units.ceil() as u64
}
fn reported_usage(v: &Value) -> Option<Usage> {
    let u = &v["usage"];
    let read = |a: &str, b: &str| u[a].as_u64().or_else(|| u[b].as_u64());
    let prompt = read("prompt_tokens", "input_tokens")?;
    let completion = u["completion_tokens"]
        .as_u64()
        .or_else(|| u["output_tokens"].as_u64())
        .unwrap_or(0);
    Some(Usage { prompt, completion })
}
fn turn_usage(v: &Value, input: &str, output: &str) -> Usage {
    reported_usage(v).unwrap_or_else(|| Usage {
        prompt: estimate_tokens(input),
        completion: estimate_tokens(output),
    })
}
impl Profile {
    pub fn save_key(&self, key: &str) -> Result<(), String> {
        if !key.is_empty() {
            set_generic_password(ID, &self.account(), key.as_bytes())
                .map_err(|_| "无法写入钥匙串".to_string())?;
        }
        Ok(())
    }
    // Read a saved key for an account; missing or unreadable entries are None.
    pub fn stored_key(account: &str) -> Option<String> {
        String::from_utf8(get_generic_password(ID, account).ok()?).ok()
    }
}
fn parse_models(json: Value) -> Result<Vec<String>, String> {
    let list = json["data"]
        .as_array()
        .or_else(|| json["models"].as_array())
        .or_else(|| json.as_array())
        .ok_or("接口没有返回模型列表，请手动填写")?;
    let mut names = list
        .iter()
        .filter_map(|item| {
            item["id"]
                .as_str()
                .or_else(|| item["name"].as_str())
                .or_else(|| item.as_str())
        })
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 512
                && !s.chars().any(|c| {
                    c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                })
        })
        .map(str::to_owned)
        .collect::<Vec<_>>();
    names.sort_unstable();
    names.dedup();
    if names.is_empty() {
        return Err("暂无可用模型，请手动填写".into());
    }
    Ok(names)
}
use std::sync::OnceLock;
use tokio::{runtime::Runtime, task::AbortHandle};
fn runtime() -> &'static Runtime {
    static RT: OnceLock<Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("启动网络运行时")
    })
}
pub fn spawn(f: impl Future<Output = ()> + Send + 'static) -> AbortHandle {
    runtime().spawn(f).abort_handle()
}
// Run a network future to completion from a plain worker thread.
pub fn block_on<F: Future>(f: F) -> F::Output {
    runtime().block_on(f)
}
fn client(is_local: bool) -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    static DIRECT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    (if is_local { &DIRECT } else { &CLIENT })
        .get_or_init(|| {
            let builder = reqwest::Client::builder();
            (if is_local {
                builder.no_proxy()
            } else {
                builder
            })
            .timeout(Duration::from_secs(60))
            .connect_timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| "无法建立连接".to_string())
        })
        .as_ref()
        .map_err(Clone::clone)
}
fn plan_body(model: &str, goal: &str, missing: Option<&str>, context: Option<&str>) -> Value {
    let mut messages = vec![json!({"role":"system","content":crate::agent::PLANNER})];
    if let Some(context) = context.filter(|c| !c.trim().is_empty()) {
        messages.push(json!({"role":"system","content":format!("最近的对话和桌面任务记录（只用于理解当前指令的指代与上下文，不要重复执行其中已完成的步骤）：\n{context}")}));
    }
    messages.push(json!({"role":"user","content":goal}));
    if let Some(name) = missing {
        messages.push(
            json!({"role":"assistant","content":json!([{"op":"open","label":name}]).to_string()}),
        );
        messages.push(json!({"role":"user","content":"本机未匹配到上述应用，尚未执行。只纠正应用名，保持原目标和其余步骤。不得改为操作当前窗口。无法确定时返回 []。"}));
    }
    json!({"model":model,"messages":messages})
}
impl Profile {
    fn with_effort(&self, mut body: Value) -> Value {
        let effort = self.effort_value();
        if !effort.is_empty() {
            body["reasoning_effort"] = json!(effort);
            if self.model.to_ascii_lowercase().contains("deepseek")
                || self.url.host_str() == Some("api.deepseek.com")
            {
                body["thinking"] = json!({"type":"enabled"});
            }
        }
        body
    }
    pub(crate) async fn request(
        &self,
        body: Value,
        key: Option<String>,
    ) -> Result<reqwest::Response, String> {
        let body = self.with_effort(body);
        self.send(
            client(local(&self.url))?.post(self.url.clone()).json(&body),
            key,
        )
        .await
    }
    pub async fn models(&self, key: Option<String>) -> Result<Vec<String>, String> {
        let request = client(local(&self.url))?
            .get(self.models_url())
            .timeout(Duration::from_secs(15));
        let mut response = self.send(request, key).await?;
        let mut buf = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| "拉取模型时连接中断")? {
            if buf.len() + chunk.len() > 4_000_000 {
                return Err("模型列表过大，请手动填写".into());
            }
            buf.extend_from_slice(&chunk);
        }
        parse_models(serde_json::from_slice(&buf).map_err(|_| "无法解析模型列表，可手动填写")?)
    }
    async fn send(
        &self,
        request: reqwest::RequestBuilder,
        key: Option<String>,
    ) -> Result<reqwest::Response, String> {
        let name = self.name();
        let account = self.account();
        let key = match key {
            Some(k) => k,
            None => tokio::task::spawn_blocking(move || {
                String::from_utf8(get_generic_password(ID, &account).ok()?).ok()
            })
            .await
            .ok()
            .flatten()
            .ok_or("请为当前地址填写 API Key")?,
        };
        let res = request
            .bearer_auth(key)
            .send()
            .await
            .map_err(|_| "连接失败，请检查 API Host 和服务状态")?;
        if !res.status().is_success() {
            let code = res.status().as_u16();
            let reason = match code {
                401 | 403 => "核对密钥和访问权限",
                400 | 422 if self.effort != 0 => "请检查模型是否支持所选推理强度，或切回默认",
                400 => "检查模型名称和请求格式",
                404 | 405 => "检查 API Host 和请求路径",
                429 => "请求受限，请检查额度或稍后重试",
                _ => "服务暂不可用",
            };
            return Err(format!("{name} · HTTP {code} · {reason}"));
        }
        Ok(res)
    }
    pub async fn test(&self, key: Option<String>) -> Result<String, String> {
        message(
            self.request(
                json!({"model":self.model,"messages":[{"role":"user","content":"Hello!"}]}),
                key,
            )
            .await?,
        )
        .await
    }
    pub async fn draft(&self, goal: String) -> Result<crate::task::Plan, String> {
        let body = json!({"model":self.model,"messages":[{"role":"system","content":"根据本次要求撰写可编辑的纯文本文档。只输出 JSON 对象，title 为不含路径和扩展名的简短文件名，content 为完整多行正文。不要声称文件已经保存。"},{"role":"user","content":goal}]});
        let raw = message(self.request(body, None).await?).await?;
        crate::task::Plan::document(
            serde_json::from_str(&raw).map_err(|_| "未收到有效文档，未写入文件")?,
        )
    }
    pub async fn plan(
        &self,
        goal: String,
        missing: Option<String>,
        context: Option<String>,
    ) -> Result<crate::task::Plan, String> {
        let res = self
            .request(
                plan_body(&self.model, &goal, missing.as_deref(), context.as_deref()),
                None,
            )
            .await?;
        Self::validate_plan(&message(res).await?, &goal, missing.as_deref())
    }
    // One agent-loop step: send the running transcript plus tool schemas and
    // return the model's text or tool calls. Providers that reject tools get a
    // plain text-only retry so the loop can still answer.
    pub async fn agent_turn(
        &self,
        messages: &[Value],
        tools: &Value,
    ) -> Result<(crate::harness::Turn, Usage), String> {
        let body = json!({"model": self.model, "messages": messages, "tools": tools});
        let res = match self.request(body.clone(), None).await {
            Err(e) if e.contains("HTTP 400") || e.contains("HTTP 422") => {
                let mut plain = body.clone();
                plain.as_object_mut().unwrap().remove("tools");
                // Tool history is invalid without tools; fall back to the
                // latest user text so the user still gets an answer.
                let text = messages
                    .iter()
                    .rev()
                    .find(|m| m["role"] == "user")
                    .and_then(|m| m["content"].as_str())
                    .unwrap_or_default();
                plain["messages"] = json!([{"role": "user", "content": text}]);
                self.request(plain, None).await?
            }
            r => r?,
        };
        let v: Value = res.json().await.map_err(|_| "无法解析模型响应")?;
        let turn = crate::harness::parse_turn(&v["choices"][0])?;
        let input = messages.iter().map(|m| m.to_string()).collect::<String>();
        let mut output = turn.content.clone();
        for call in &turn.calls {
            output.push_str(&call.args.to_string());
        }
        let usage = turn_usage(&v, &input, &output);
        Ok((turn, usage))
    }
    // Plain answer without tools, used to summarize partial results when the
    // agent step budget runs out.
    pub async fn answer(&self, system: &str, user: &str) -> Result<(String, Usage), String> {
        let messages = json!([
            {"role": "system", "content": system},
            {"role": "user", "content": user}
        ]);
        let body = json!({"model": self.model, "messages": messages});
        let raw = message(self.request(body, None).await?).await?;
        let usage = Usage {
            prompt: estimate_tokens(system) + estimate_tokens(user),
            completion: estimate_tokens(&raw),
        };
        Ok((raw, usage))
    }
    // Read the fetched search results and draft a plain-text desktop document.
    pub async fn summarize(
        &self,
        query: &str,
        instruction: &str,
        material: &str,
    ) -> Result<crate::document::Draft, String> {
        let system = "你是 WaLi 的资料整理助手。根据用户要求和下面的联网搜索资料，用中文整理成一份可保存的纯文本。只输出 JSON 对象，格式为 {\"title\":\"简短文件名\",\"content\":\"完整正文\"}。title 不超过 18 个字，不含路径、扩展名、冒号或斜杠；content 条理清晰，可含小标题和编号列表，只依据给出的资料，标注信息来源，不编造资料中没有的事实；资料为空或与请求无关时如实说明未获取到可靠内容。";
        let user =
            format!("用户要求：{instruction}\n搜索关键词：{query}\n\n联网搜索资料：\n{material}");
        let body = json!({"model":self.model,"messages":[{"role":"system","content":system},{"role":"user","content":user}]});
        let raw = message(self.request(body, None).await?).await?;
        let trimmed = raw.trim();
        let start = trimmed.find('{').ok_or("未收到有效整理结果")?;
        let end = trimmed.rfind('}').ok_or("未收到有效整理结果")?;
        let value: Value =
            serde_json::from_str(&trimmed[start..=end]).map_err(|_| "整理结果格式无效")?;
        serde_json::from_value::<crate::document::Draft>(value)
            .map_err(|_| "整理结果字段无效".into())
    }
    fn validate_plan(
        raw: &str,
        goal: &str,
        missing: Option<&str>,
    ) -> Result<crate::task::Plan, String> {
        // An empty plan means this grammar cannot express the task. When the
        // local router already classifies the utterance as a desktop command
        // (callers arrive here only after those guards), hand the request to
        // the on-screen agent instead of failing; plain questions stay out.
        // Offer observation, never start capture or execute anything here.
        if missing.is_none()
            && !matches!(
                crate::navigation::route(goal),
                crate::navigation::Route::Other
            )
            && serde_json::from_str::<Vec<Value>>(raw).is_ok_and(|v| v.is_empty())
        {
            return crate::task::Plan::assist(goal, false);
        }
        if let Some(name) = missing
            && serde_json::from_str::<Vec<Value>>(raw).is_ok_and(|v| v.is_empty())
        {
            return Err(format!(
                "未在本机找到「{name}」。请说出准确的应用名称，或换一种说法，例如「打开默认浏览器」"
            ));
        }
        let plan = crate::task::Plan::parse_for(raw, goal)?;
        if let Some(name) = missing
            && plan.opening().is_none_or(|label| label == name)
        {
            return Err("未能确定其他匹配的应用，请直接说出应用全名".into());
        }
        Ok(plan)
    }
}
pub(crate) async fn message(res: reqwest::Response) -> Result<String, String> {
    let v: Value = res.json().await.map_err(|_| "无法解析模型响应")?;
    v["choices"][0]["message"]["content"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && v["choices"][0]["finish_reason"] != "length")
        .map(String::from)
        .ok_or("未收到完整回复".into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_plan_can_only_offer_screen_review_for_an_action() {
        let p = Profile::validate_plan("[ ]", "帮我找到工具栏并点一下", None).unwrap();
        assert!(p.pilot() && p.needs_video() && p.requires_ax());
        assert!(Profile::validate_plan("[]", "如何打开浏览器？", None).is_err());
        let err = Profile::validate_plan("[]", "帮我打开浏览器", Some("浏览器")).unwrap_err();
        assert!(
            err.contains("浏览器") && err.contains("未在本机找到"),
            "{err}"
        );
    }
    #[test]
    fn plan_excludes_history() {
        let p = plan_body("model", "目标", None, None);
        assert_eq!(p["messages"].as_array().unwrap().len(), 2);
        assert_eq!(p["messages"][1]["content"], "目标");
    }
    #[test]
    fn feedback_requires_a_new_open_target() {
        let goal = "帮我调出平时上网用的浏览器";
        let missing = Some("平时上网用的浏览器");
        let body = plan_body("model", goal, missing, None);
        assert_eq!(body["messages"].as_array().unwrap().len(), 4);
        assert!(
            body["messages"][3]["content"]
                .as_str()
                .unwrap()
                .contains("尚未执行")
        );
        for raw in [
            r#"[{"op":"open","label":"平时上网用的浏览器"}]"#,
            r#"[{"op":"press","label":"确定"}]"#,
            r#"[{"op":"open","label":"Safari"}]"#,
        ] {
            assert!(Profile::validate_plan(raw, goal, missing).is_err());
        }
        let corrected =
            Profile::validate_plan(r#"[{"op":"open","label":"默认浏览器"}]"#, goal, missing)
                .unwrap();
        assert_eq!(corrected.single_open(), Some("默认浏览器"));
    }
    #[test]
    #[ignore = "requires the optional local gateway and a token on stdin"]
    fn local_gateway_live() {
        let mut token = String::new();
        std::io::stdin().read_line(&mut token).unwrap();
        let key = token.trim();
        assert!(!key.is_empty());
        let profile = Profile::preset(3);
        assert_eq!(
            profile.url.as_str(),
            "http://127.0.0.1:8777/v1/chat/completions"
        );
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let start = std::time::Instant::now();
                let reply = profile
                    .test(Some(key.into()))
                    .await
                    .expect("connection test");
                assert!(!reply.trim().is_empty());
                println!("POST JSON OK, {} ms", start.elapsed().as_millis());
                let body = json!({"model":&profile.model,"messages":[{"role":"user","content":"仅回复 OK"}]});
                let res = profile
                    .request(body, Some(key.into()))
                    .await
                    .expect("chat request");
                let answer = message(res).await.expect("chat response");
                assert!(!answer.trim().is_empty());
                println!("chat OK: {answer}");
            });
    }

    #[test]
    fn effort_applies_to_chat_and_tools() {
        let mut p = Profile::preset(1);
        let body = json!({"messages":[],"tools":[]});
        assert_eq!(p.with_effort(body.clone()), body);
        p.effort = 3;
        let deep = p.with_effort(body.clone());
        assert_eq!(deep["reasoning_effort"], "max");
        assert_eq!(deep["thinking"]["type"], "enabled");
        let mut p = Profile::preset(0);
        p.effort = 2;
        let open = p.with_effort(body);
        assert_eq!(open["reasoning_effort"], "medium");
        assert!(open.get("thinking").is_none());
    }
    #[test]
    fn model_lists() {
        assert_eq!(
            parse_models(
                json!({"data":[{"id":"z"},{"id":"a"},{"id":"a"},{"id":null},{"id":"bad\nkey"}]})
            )
            .unwrap(),
            ["a", "z"]
        );
        assert_eq!(
            parse_models(json!({"models":["beta",{"name":"alpha"}]})).unwrap(),
            ["alpha", "beta"]
        );
        assert!(parse_models(json!({"data":[]})).is_err());
        assert!(parse_models(json!({"error":"bad"})).is_err())
    }
    #[test]
    #[ignore = "requires the local gateway and API key on stdin"]
    fn models_live() {
        let mut token = String::new();
        std::io::stdin().read_line(&mut token).unwrap();
        let p = Profile::preset(3);
        assert_eq!(p.models_url().as_str(), "http://127.0.0.1:8777/v1/models");
        let result = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(p.models(Some(token.trim().into())))
            .unwrap();
        println!(
            "models={} configured_model_present={}",
            result.len(),
            result.contains(&p.model)
        );
    }
}
