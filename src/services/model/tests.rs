// [INPUT]: model.rs的公开与内部接口。
// [OUTPUT]: 验证调用模型并解析流式输出。
// [POS]: 仅在测试构建中编译，由 services/model.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
#[test]
fn cancellation_aborts_a_pending_model_future() {
    let cancel = crate::task::Cancel::default();
    let token = cancel.clone();
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (dropped_tx, dropped_rx) = std::sync::mpsc::channel();
    let (result_tx, result_rx) = std::sync::mpsc::channel();
    struct Dropped(std::sync::mpsc::Sender<()>);
    impl Drop for Dropped {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }
    let worker = std::thread::spawn(move || {
        let result = cancellable::<()>(&token, async move {
            let _guard = Dropped(dropped_tx);
            entered_tx.send(()).unwrap();
            std::future::pending().await
        });
        result_tx.send(result).unwrap();
    });
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    cancel.stop();
    assert!(result_rx.recv_timeout(Duration::from_secs(1)).unwrap().is_err());
    dropped_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    worker.join().unwrap();
}
#[test]
fn precancelled_work_never_polls_the_model_future() {
    let cancel = crate::task::Cancel::default();
    cancel.stop();
    let result = cancellable::<()>(&cancel, async {
        panic!("cancelled future must not run");
    });
    assert!(result.is_err());
}
#[test]
fn correction_aborts_old_model_wait_without_ending_task() {
    let task = crate::task::Cancel::default();
    let old = task.scoped();
    let (ready, entered) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        cancellable::<()>(&old, async move {
            ready.send(()).unwrap();
            std::future::pending().await
        })
    });
    entered.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(task.revise());
    assert_eq!(worker.join().unwrap().unwrap_err(), "意图已更新");
    task.check().unwrap();
}
#[test]
fn streamed_tool_calls_wait_for_complete_payloads_and_usage() {
    let wire = concat!(
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"观察\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_A\",\"function\":{\"name\":\"key_press\",\"arguments\":\"{\\\"key\\\":\"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"return\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":90,\"completion_tokens\":12}}\n\n",
        "data: [DONE]\n\n"
    );
    let timing = crate::diagnostics::performance::Span::new("test_stream");
    let (choice, usage, streaming) =
        block_on(read_agent_response(mock_response("text/event-stream", wire), &timing)).unwrap();
    let turn = crate::harness::parse_turn(&choice).unwrap();
    assert!(streaming);
    assert_eq!(turn.calls[0].args, json!({"key":"return"}));
    assert_eq!(
        usage.unwrap(),
        Usage {
            prompt: 90,
            completion: 12
        }
    );
    assert_eq!(choice["message"]["reasoning_content"], "观察");
    let unfinished = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"key_press\",\"arguments\":\"{\\\"key\\\":\\\"return\\\"}\"}}]}}]}\n\ndata: [DONE]\n\n";
    assert!(
        block_on(read_agent_response(
            mock_response("text/event-stream", unfinished),
            &timing
        ))
        .is_err()
    );
}
#[test]
fn sealed_decision_does_not_wait_for_a_stalled_usage_tail() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (release, wait) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut request = Vec::new();
        let mut byte = [0];
        while !request.ends_with(b"\r\n\r\n") {
            socket.read_exact(&mut byte).unwrap();
            request.push(byte[0]);
        }
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"key_press\",\"arguments\":\"{\\\"key\\\":\\\"return\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n").unwrap();
        // The HTTP response remains open until the client returns.
        wait.recv_timeout(Duration::from_secs(2)).is_ok()
    });
    let timing = crate::diagnostics::performance::Span::new("test_tail");
    let response = block_on(async {
        reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap()
            .get(url)
            .send()
            .await
            .unwrap()
    });
    let start = std::time::Instant::now();
    let result = block_on(read_agent_response(response, &timing));
    let elapsed = start.elapsed();
    let _ = release.send(());
    assert!(server.join().unwrap(), "client waited for the connection to close");
    let (choice, usage, streaming) = result.unwrap();
    assert!(streaming && usage.is_none());
    assert_eq!(crate::harness::parse_turn(&choice).unwrap().calls[0].name, "key_press");
    println!(
        "sealed decision returned in {} ms despite stalled HTTP tail",
        elapsed.as_millis()
    );
}
#[test]
fn screen_usage_uses_provider_counts_and_rejects_truncated_actions() {
    let timing = crate::diagnostics::performance::Span::new("test_screen");
    let body = json!({"choices":[{"message":{"content":"{\"action\":\"done\",\"note\":\"8\"}"},"finish_reason":"stop"}],
        "usage":{"prompt_tokens":123,"completion_tokens":17}});
    let response = mock_response("application/json", &body.to_string());
    let (raw, usage, streaming) = block_on(read_screen_response(response, "input", &timing)).unwrap();
    assert!(!streaming);
    assert!(raw.contains("done"));
    assert_eq!(
        usage,
        Usage {
            prompt: 123,
            completion: 17
        }
    );
    let mut truncated = body;
    truncated["choices"][0]["finish_reason"] = json!("length");
    let response = mock_response("application/json", &truncated.to_string());
    assert!(block_on(read_screen_response(response, "input", &timing)).is_err());
    let wire = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"{\\\"action\\\":\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"\\\"done\\\",\\\"note\\\":\\\"8\\\"}\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":123,\"completion_tokens\":17}}\n\n"
    );
    let (raw, usage, streaming) = block_on(read_screen_response(
        mock_response("text/event-stream", wire),
        "input",
        &timing,
    ))
    .unwrap();
    assert!(streaming);
    assert_eq!(serde_json::from_str::<Value>(&raw).unwrap()["note"], "8");
    assert_eq!(usage.prompt, 123);
}
#[test]
fn image_bytes_are_excluded_from_fallback_text_token_estimates() {
    let body = json!({"messages":[{"role":"user","content":[
        {"type":"text","text":"read the result"},
        {"type":"image_url","image_url":{"url":format!("data:image/jpeg;base64,{}","x".repeat(100_000))}}
    ]}]});
    let input = screen_input(&body);
    assert!(input.contains("read the result"));
    assert!(!input.contains("base64"));
    assert!(estimate_tokens(&input) < 100);
    let body = json!({"choices":[{"message":{"content":"ok"},"finish_reason":"stop"}]});
    let response = mock_response("application/json", &body.to_string());
    let timing = crate::diagnostics::performance::Span::new("test_screen");
    let (_, usage, _) = block_on(read_screen_response(response, &input, &timing)).unwrap();
    assert_eq!(usage.prompt, estimate_tokens(&input));
}
fn mock_response(content_type: &str, body: &str) -> reqwest::Response {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let server = std::thread::spawn(move || {
        let (mut connection, _) = listener.accept().unwrap();
        connection.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut request = Vec::new();
        let mut byte = [0];
        while !request.ends_with(b"\r\n\r\n") {
            connection.read_exact(&mut byte).unwrap();
            request.push(byte[0]);
        }
        connection.write_all(response.as_bytes()).unwrap();
    });
    let response = block_on(async {
        reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap()
            .get(url)
            .send()
            .await
    })
    .unwrap();
    server.join().unwrap();
    response
}
#[test]
fn conversation_stream_returns_deltas_and_reported_usage() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"你好\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"。\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":2}}\n\n",
        "data: [DONE]\n\n"
    );
    let response = mock_response("text/event-stream", body);
    let mut deltas = Vec::new();
    let (answer, usage) = block_on(read_conversation(response, "input", |s| deltas.push(s))).unwrap();
    assert_eq!(deltas, ["你好", "。"]);
    assert_eq!(answer, "你好。");
    assert_eq!((usage.prompt, usage.completion), (9, 2));
}
#[test]
fn conversation_json_fallback_and_truncation() {
    let response = mock_response(
        "application/json",
        r#"{"choices":[{"message":{"content":"完整回答"},"finish_reason":"stop"}]}"#,
    );
    let mut deltas = Vec::new();
    let (answer, _) = block_on(read_conversation(response, "input", |s| deltas.push(s))).unwrap();
    assert_eq!(deltas, [answer]);
    for body in [
        r#"{"choices":[{"message":{"content":"不完整"},"finish_reason":"length"}]}"#,
        r#"{"choices":[{"message":{"tool_calls":[{"function":{"name":"ui_click","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}"#,
    ] {
        assert!(
            block_on(read_conversation(
                mock_response("application/json", body),
                "input",
                |_| {}
            ))
            .is_err()
        );
    }
}
#[test]
fn incomplete_stream_cannot_be_reported_as_complete() {
    for tail in [
        "",
        "data: {\"choices\":[{\"finish_reason\":\"length\"}]}\n\n",
        "data: {\"error\":{\"message\":\"failed\"}}\n\n",
    ] {
        let body = format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"部分\"}}}}]}}\n\n{tail}");
        let mut visible = String::new();
        assert!(
            block_on(read_conversation(
                mock_response("text/event-stream", &body),
                "input",
                |s| visible.push_str(&s)
            ))
            .is_err()
        );
        assert_eq!(visible, "部分");
    }
}
#[test]
fn empty_plan_can_only_offer_screen_review_for_an_action() {
    let p = Profile::validate_plan("[ ]", "帮我找到工具栏并点一下", None).unwrap();
    assert!(p.pilot() && p.needs_video() && p.requires_ax());
    assert!(Profile::validate_plan("[]", "如何打开浏览器？", None).is_err());
    let err = Profile::validate_plan("[]", "帮我打开浏览器", Some("浏览器")).unwrap_err();
    assert!(err.contains("浏览器") && err.contains("未在本机找到"), "{err}");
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
    assert!(body["messages"][3]["content"].as_str().unwrap().contains("尚未执行"));
    for raw in [
        r#"[{"op":"open","label":"平时上网用的浏览器"}]"#,
        r#"[{"op":"press","label":"确定"}]"#,
        r#"[{"op":"open","label":"Safari"}]"#,
    ] {
        assert!(Profile::validate_plan(raw, goal, missing).is_err());
    }
    let corrected = Profile::validate_plan(r#"[{"op":"open","label":"默认浏览器"}]"#, goal, missing).unwrap();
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
    assert_eq!(profile.url.as_str(), "http://127.0.0.1:8777/v1/chat/completions");
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let start = std::time::Instant::now();
            let reply = profile.test(Some(key.into())).await.expect("connection test");
            assert!(!reply.trim().is_empty());
            println!("POST JSON OK, {} ms", start.elapsed().as_millis());
            let body = json!({"model":&profile.model,"messages":[{"role":"user","content":"仅回复 OK"}]});
            let res = profile.request(body, Some(key.into())).await.expect("chat request");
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
        parse_models(json!({"data":[{"id":"z"},{"id":"a"},{"id":"a"},{"id":null},{"id":"bad\nkey"}]})).unwrap(),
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
