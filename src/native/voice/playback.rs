// [INPUT]: 系统合成器和下行PCM。
// [OUTPUT]: 播放系统朗读或豆包返回音频。
// [POS]: 由 native/voice.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

use super::*;
use std::sync::atomic::{AtomicU64, AtomicUsize};
struct AudioOut {
    engine: Retained<AnyObject>,
    node: Retained<AnyObject>,
    format: Retained<AnyObject>,
    rate: i32,
    running: bool,
    // 引擎由外部持有（豆包输入引擎）：halt 只停播放节点，不动引擎与麦克风 tap。
    shared: bool,
}
impl AudioOut {
    unsafe fn open(rate: i32, shared: Option<Retained<AnyObject>>) -> Option<Self> {
        let borrowed = shared.is_some();
        let engine = match shared {
            Some(engine) => engine,
            None => msg_send![class!(AVAudioEngine), new],
        };
        let node: Retained<AnyObject> = msg_send![class!(AVAudioPlayerNode), new];
        let alloc: Allocated<AnyObject> = msg_send![class!(AVAudioFormat), alloc];
        let format: Option<Retained<AnyObject>> =
            msg_send![alloc, initStandardFormatWithSampleRate: rate as f64, channels: 1u32];
        let format = format?;
        let _: () = msg_send![&*engine, attachNode:&*node];
        let mixer: Obj = msg_send![&*engine, mainMixerNode];
        if mixer.is_null() {
            return None;
        }
        let _: () = msg_send![&*engine, connect:&*node, to:mixer, format:&*format];
        let ok: Bool = msg_send![&*engine, startAndReturnError: std::ptr::null_mut::<Obj>()];
        if !ok.as_bool() {
            return None;
        }
        Some(Self {
            engine,
            node,
            format,
            rate,
            running: true,
            shared: borrowed,
        })
    }
    unsafe fn ensure_running(&mut self) -> bool {
        if self.running {
            let on: Bool = msg_send![&*self.engine, isRunning];
            if on.as_bool() {
                return true;
            }
        }
        let ok: Bool = msg_send![&*self.engine, startAndReturnError: std::ptr::null_mut::<Obj>()];
        self.running = ok.as_bool();
        self.running
    }
    unsafe fn schedule(
        &self,
        samples: &[f32],
        pending: &Arc<AtomicUsize>,
        cancel: &Arc<AtomicU64>,
        epoch: u64,
    ) -> bool {
        let alloc: Allocated<AnyObject> = msg_send![class!(AVAudioPCMBuffer), alloc];
        let buf: Option<Retained<AnyObject>> =
            msg_send![alloc, initWithPCMFormat:&*self.format, frameCapacity:samples.len() as u32];
        let Some(buf) = buf else {
            return false;
        };
        let _: () = msg_send![&*buf, setFrameLength:samples.len() as u32];
        let data: *const *mut f32 = msg_send![&*buf, floatChannelData];
        if data.is_null() || (*data).is_null() {
            return false;
        }
        std::ptr::copy_nonoverlapping(samples.as_ptr(), *data, samples.len());
        let pending = pending.clone();
        let cancel = cancel.clone();
        let callback = RcBlock::new(move |_: isize| {
            if cancel.load(Ordering::Acquire) == epoch {
                let _ = pending.fetch_update(Ordering::AcqRel, Ordering::Acquire, |v| Some(v.saturating_sub(1)));
            }
        });
        let _: () = msg_send![&*self.node,
            scheduleBuffer:&*buf,
            completionCallbackType:2isize,
            completionHandler:&*callback];
        true
    }
    unsafe fn halt(&mut self) {
        let _: () = msg_send![&*self.node, stop];
        if !self.shared {
            let _: () = msg_send![&*self.engine, stop];
        }
        self.running = false;
    }
}
// 豆包实时语音的下行 PCM 播放器：24kHz pcm_s16le 解码为 f32 后直接排队播放。
// 与 Reader 独立，打断时整体停掉并丢弃尚未播完的块。
pub(in crate::native) struct PcmPlayer {
    out: Option<AudioOut>,
    // 豆包全双工：下行播放复用麦克风输入的同一个 AVAudioEngine。此前输入 AEC
    // 引擎与独立播放引擎并存，第二个引擎启动时 CoreAudio 重整音频会话会让输入
    // tap 停摆（3 秒无帧，看门狗误判「未收到音频」直接拆掉会话）。单引擎全双工
    // 下，AEC 的回声参考还包含本端外放，回声消除才真正生效。
    shared: Option<Retained<AnyObject>>,
    pending: Arc<AtomicUsize>,
    cancel: Arc<AtomicU64>,
    epoch: u64,
    played: bool,
}
impl PcmPlayer {
    pub fn new() -> Self {
        Self {
            out: None,
            shared: None,
            pending: Arc::new(AtomicUsize::new(0)),
            cancel: Arc::new(AtomicU64::new(0)),
            epoch: 0,
            played: false,
        }
    }
    pub unsafe fn bind(&mut self, engine: Retained<AnyObject>) {
        self.stop();
        self.out = None;
        self.shared = Some(engine);
    }
    pub unsafe fn unbind(&mut self) {
        self.stop();
        self.out = None;
        self.shared = None;
    }
    pub unsafe fn push(&mut self, samples: &[f32], rate: i32) {
        if samples.is_empty() || rate <= 0 {
            return;
        }
        if self.out.as_ref().is_none_or(|o| o.rate != rate) {
            self.out = AudioOut::open(rate, self.shared.clone());
            self.played = false;
        }
        let Some(out) = self.out.as_ref() else { return };
        self.pending.fetch_add(1, Ordering::AcqRel);
        if !out.schedule(samples, &self.pending, &self.cancel, self.epoch) {
            self.pending
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |v| Some(v.saturating_sub(1)))
                .ok();
            self.played = false;
            return;
        }
        self.played = true;
        if let Some(out) = self.out.as_mut()
            && out.ensure_running()
        {
            let playing: Bool = msg_send![&*out.node, isPlaying];
            if !playing.as_bool() {
                let _: () = msg_send![&*out.node, play];
            }
        }
    }
    pub unsafe fn stop(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.cancel.store(self.epoch, Ordering::Release);
        self.pending.store(0, Ordering::Release);
        self.played = false;
        if let Some(out) = self.out.as_mut() {
            out.halt();
        }
        // 保留已建立的 AudioOut（格式固定 24k）：打断后引擎已停、不再占用设备，
        // 下一轮音频到达时直接复用，省去重建 AVAudioEngine 的延迟。
    }
    pub unsafe fn poll(&mut self) {
        if self.pending.load(Ordering::Acquire) == 0 {
            self.played = false;
        }
        if self.played {
            let paused = match self.out.as_ref() {
                Some(out) => {
                    let playing: Bool = msg_send![&*out.node, isPlaying];
                    !playing.as_bool()
                }
                None => false,
            };
            if paused
                && self.pending.load(Ordering::Acquire) > 0
                && let Some(out) = self.out.as_mut()
                && out.ensure_running()
            {
                let _: () = msg_send![&*out.node, play];
            }
        }
    }
}

pub(in crate::native) struct Reader {
    speaker: Retained<AnyObject>,
}
impl Reader {
    pub unsafe fn new() -> Self {
        Self {
            speaker: msg_send![class!(NSSpeechSynthesizer), new],
        }
    }
    pub unsafe fn busy(&self) -> bool {
        let speaking: Bool = msg_send![&*self.speaker, isSpeaking];
        speaking.as_bool()
    }
    pub unsafe fn speak(&self, part: &str) -> bool {
        let ok: Bool = msg_send![&*self.speaker, startSpeakingString:&*ns(part)];
        ok.as_bool()
    }
    pub unsafe fn stop(&self) {
        let _: () = msg_send![&*self.speaker, stopSpeaking];
    }
}
impl Drop for Reader {
    fn drop(&mut self) {
        unsafe { self.stop() };
    }
}

// 实时会话验收用单声道 PCM16 WAV。
pub(in crate::native) fn wav(samples: &[f32], rate: i32) -> Vec<u8> {
    let pcm: Vec<i16> = samples
        .iter()
        .map(|&x| x.clamp(-1., 1.) * 32768.)
        .map(|v| v as i16)
        .collect();
    let byte_len = pcm.len() * 2;
    let mut out = Vec::with_capacity(44 + byte_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + byte_len as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&(rate as u32).to_le_bytes());
    out.extend_from_slice(&(rate as u32 * 2).to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(byte_len as u32).to_le_bytes());
    for word in pcm {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out
}

#[test]
fn wav_header_matches_payload() {
    let samples = [0.25f32, -0.25, 0.5];
    let bytes = wav(&samples, 22050);
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"WAVE");
    assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 36 + 6);
    assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 22050);
    assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().unwrap()), 6);
    // 0.25 -> 8192
    assert_eq!(i16::from_le_bytes(bytes[44..46].try_into().unwrap()), 8192);
}
