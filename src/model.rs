use security_framework::passwords::{get_generic_password, set_generic_password};
use serde_json::{Value, json};
use std::time::Duration;
pub const ID: &str = "cn.xiaofuge.ai";
use crate::connection::{Profile, local};
impl Profile {
    pub fn save_key(&self, key: &str) -> Result<(), String> {
        if !key.is_empty() {
            set_generic_password(ID, &self.account(), key.as_bytes())
                .map_err(|_| "无法写入钥匙串".to_string())?;
        }
        Ok(())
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
fn payload(model: &str, history: Vec<(String, String)>, prompt: String) -> Value {
    let mut messages = vec![
        json!({"role":"system","content":"你是 WaLi 桌面对话助手。简洁地用用户的语言回答。你只收到对话文字，看不到屏幕，不能声称已操作电脑。用户可按「桌面任务」让客户端单独生成操作计划。"}),
    ];
    for (q, a) in history {
        messages.push(json!({"role":"user","content":q}));
        messages.push(json!({"role":"assistant","content":a}));
    }
    messages.push(json!({"role":"user","content":prompt}));
    json!({"model":model,"messages":messages})
}
use std::sync::OnceLock;
use tokio::{runtime::Runtime, task::AbortHandle};
pub fn spawn(f: impl Future<Output = ()> + Send + 'static) -> AbortHandle {
    static RT: OnceLock<Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("启动网络运行时")
    })
    .spawn(f)
    .abort_handle()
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
fn plan_body(model: &str, goal: String) -> Value {
    json!({"model":model,"messages":[{"role":"system","content":crate::task::PROMPT},{"role":"user","content":goal}]})
}
impl Profile {
    async fn request(&self, body: Value, key: Option<String>) -> Result<reqwest::Response, String> {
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
    pub async fn plan(&self, goal: String) -> Result<crate::task::Plan, String> {
        let res = self.request(plan_body(&self.model, goal), None).await?;
        crate::task::Plan::parse(&message(res).await?)
    }
    pub async fn stream(
        &self,
        history: Vec<(String, String)>,
        prompt: String,
        emit: impl FnMut(String),
    ) -> Result<String, String> {
        let mut body = payload(&self.model, history, prompt);
        body["stream"] = json!(true);
        let res = self.request(body, None).await?;
        decode_stream(res, emit).await
    }
}
async fn decode_stream(
    mut res: reqwest::Response,
    mut emit: impl FnMut(String),
) -> Result<String, String> {
    if res
        .headers()
        .get("content-type")
        .and_then(|h| h.to_str().ok())
        .is_some_and(|s| s.contains("application/json"))
    {
        return message(res).await;
    }
    let mut s = StreamDecoder::default();
    while let Some(bytes) = res.chunk().await.map_err(|_| "连接中断，回复不完整")? {
        s.push(&bytes, &mut emit)?;
        if s.done {
            break;
        }
    }
    s.push(b"\n", &mut emit)?;
    s.finish()
}
async fn message(res: reqwest::Response) -> Result<String, String> {
    let v: Value = res.json().await.map_err(|_| "无法解析模型响应")?;
    v["choices"][0]["message"]["content"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && v["choices"][0]["finish_reason"] != "length")
        .map(String::from)
        .ok_or("未收到完整回复".into())
}
#[derive(Default)]
struct StreamDecoder {
    buf: Vec<u8>,
    answer: String,
    done: bool,
}
impl StreamDecoder {
    fn push(&mut self, chunk: &[u8], emit: &mut impl FnMut(String)) -> Result<(), String> {
        for &b in chunk {
            if self.done {
                break;
            }
            if b != b'\n' {
                self.buf.push(b);
                if self.buf.len() > 1_000_000 {
                    return Err("模型事件过长".into());
                }
                continue;
            }
            let line = std::str::from_utf8(&self.buf)
                .map_err(|_| "回复编码错误")?
                .trim();
            if let Some(data) = line.strip_prefix("data:").map(str::trim) {
                if data == "[DONE]" {
                    self.done = true;
                    break;
                }
                let v: Value = serde_json::from_str(data).map_err(|_| "流式响应格式错误")?;
                if v.get("error").is_some() {
                    return Err("模型返回错误".into());
                }
                let choice = &v["choices"][0];
                if let Some(text) = choice["delta"]["content"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                {
                    if self.answer.len() + text.len() > 512_000 {
                        return Err("回复超过本地长度限制".into());
                    }
                    self.answer.push_str(text);
                    emit(text.into());
                }
                if let Some(reason) = choice["finish_reason"].as_str() {
                    if reason != "stop" {
                        return Err(format!("回复未完成 · {reason}"));
                    }
                    self.done = true;
                }
            }
            self.buf.clear()
        }
        Ok(())
    }
    fn finish(self) -> Result<String, String> {
        if self.done && !self.answer.trim().is_empty() {
            Ok(self.answer)
        } else {
            Err("未收到完整回复".into())
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_text() {
        let v = payload("test", vec![("A".into(), "B".into())], "C".into());
        assert_eq!(v["messages"][3]["content"], "C");
        assert!(!v.to_string().contains("image"));
    }
    #[test]
    fn plan_excludes_history() {
        let p = plan_body("model", "目标".into());
        assert_eq!(p["messages"].as_array().unwrap().len(), 2);
        assert_eq!(p["messages"][1]["content"], "目标");
    }
    #[test]
    fn split_utf8() {
        let mut s = StreamDecoder::default();
        let mut out = String::new();
        let bytes = ": ping\r\ndata: {\"choices\":[{\"delta\":{\"reasoning_content\":\"hidden\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"你好\"}}]}\r\n\ndata: [DONE]\n";
        for b in bytes.as_bytes() {
            s.push(&[*b], &mut |t| out.push_str(&t)).unwrap()
        }
        assert_eq!(out, "你好");
        assert_eq!(s.finish().unwrap(), out);
    }
    #[test]
    fn truncated_is_not_success() {
        let mut s = StreamDecoder::default();
        s.push(
            b"data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n",
            &mut |_| {},
        )
        .unwrap();
        assert!(s.finish().is_err());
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
                let mut body = payload(&profile.model, vec![], "仅回复 OK".into());
                body["stream"] = json!(true);
                let res = profile
                    .request(body, Some(key.into()))
                    .await
                    .expect("chat request");
                let mut events = 0;
                let answer = decode_stream(res, |_| events += 1)
                    .await
                    .expect("chat response");
                assert!(!answer.trim().is_empty());
                println!("chat OK, streamed text events: {events}");
            });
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
