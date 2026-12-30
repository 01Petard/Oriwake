// [INPUT]: 招呼语和音频采样。
// [OUTPUT]: 验证开场回声抑制窗口。
// [POS]: 仅在测试构建中编译，由 realtime/doubao.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;

#[test]
fn mic_gate_is_inactive_before_being_armed() {
    let gate = MicGate::new();
    assert!(!gate.active(Instant::now()));
}

#[test]
fn armed_gate_silences_upstream_and_releases_on_greeting_audio_done() {
    let mut gate = MicGate::new();
    let now = Instant::now();
    gate.arm(now);
    assert!(gate.active(now + Duration::from_secs(1)));
    assert!(gate.active(now + GREETING_GATE_WINDOW - Duration::from_millis(1)));
    assert!(!gate.active(now + GREETING_GATE_WINDOW));

    let mut queue: VecDeque<u8> = (0u8..=255).collect();
    let chunk = greeting_gate_chunk(&gate, &mut queue, now + Duration::from_millis(100));
    assert!(chunk.iter().all(|b| *b == 0));
    assert_eq!(queue.len(), 256);

    gate.release(now + Duration::from_secs(2));
    assert!(gate.active(now + Duration::from_secs(2) + Duration::from_millis(100)));
    let chunk = greeting_gate_chunk(&gate, &mut queue, now + Duration::from_secs(3));
    assert!(chunk.iter().any(|b| *b != 0));
    assert!(queue.len() < 256);
}

#[test]
fn gate_releases_only_for_greeting_completion_events() {
    let mut gate = MicGate::new();
    let now = Instant::now();
    gate.arm(now);
    let mut queue: VecDeque<u8> = VecDeque::new();
    let chunk = greeting_gate_chunk(&gate, &mut queue, now + Duration::from_millis(50));
    assert!(chunk.iter().all(|b| *b == 0));
}
