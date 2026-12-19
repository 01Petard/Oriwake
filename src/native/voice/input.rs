use super::*;
use std::sync::atomic::{AtomicU32, AtomicU64};
use std::time::Duration;

// Designed for the realtime tap: no blocking, allocations, file IO or transcripts.
#[derive(Default)]
pub(super) struct Meter {
    frames: AtomicU64,
    peak: AtomicU32,
    rms: AtomicU32,
}
impl Meter {
    pub fn measure(&self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        let mut sum = 0f64;
        let mut peak = 0f32;
        for &x in samples {
            peak = peak.max(x.abs());
            sum += f64::from(x) * f64::from(x);
        }
        let rms = (sum / samples.len() as f64).sqrt() as f32;
        self.peak.fetch_max(peak.to_bits(), Ordering::Relaxed);
        self.rms.fetch_max(rms.to_bits(), Ordering::Relaxed);
        self.frames
            .fetch_add(samples.len() as u64, Ordering::Release);
    }
    pub fn take(&self) -> (u64, f32, f32) {
        (
            self.frames.swap(0, Ordering::AcqRel),
            f32::from_bits(self.peak.swap(0, Ordering::Relaxed)),
            f32::from_bits(self.rms.swap(0, Ordering::Relaxed)),
        )
    }
}

// One bounded, explicit diagnostics run. No recognizer or model is initialized.
pub(crate) unsafe fn diagnostic() {
    let permission: isize =
        msg_send![class!(AVCaptureDevice),authorizationStatusForMediaType:&*ns("soun")];
    if permission == 0 {
        let (tx, rx) = mpsc::channel();
        let grant = RcBlock::new(move |allowed: Bool| {
            let _ = tx.send(allowed.as_bool());
        });
        let _: () = msg_send![class!(AVCaptureDevice),requestAccessForMediaType:&*ns("soun"),completionHandler:&*grant];
        if rx.recv_timeout(Duration::from_secs(60)) != Ok(true) {
            println!("microphone permission unavailable");
            return;
        }
    } else if permission != 3 {
        println!("microphone access unavailable: {permission}");
        return;
    }
    let device: Obj = msg_send![class!(AVCaptureDevice),defaultDeviceWithMediaType:&*ns("soun")];
    if device.is_null() {
        println!("no default microphone");
        return;
    }
    let name: *const NSString = msg_send![device, localizedName];
    let engine: Retained<AnyObject> = msg_send![class!(AVAudioEngine), new];
    let input: Obj = msg_send![&*engine, inputNode];
    let format: Obj = msg_send![input,outputFormatForBus:0usize];
    let channels: u32 = msg_send![format, channelCount];
    let rate: f64 = msg_send![format, sampleRate];
    println!("device={} channels={channels} rate={rate}", *name);
    if channels == 0 || rate <= 0. {
        return;
    }
    let meter = Arc::new(Meter::default());
    let levels = meter.clone();
    let tap = RcBlock::new(move |pcm: Obj, _: Obj| levels.measure(channel(&*pcm)));
    let _: () =
        msg_send![input,installTapOnBus:0usize,bufferSize:1024u32,format:format,block:&*tap];
    let ok: Bool = msg_send![&*engine,startAndReturnError:std::ptr::null_mut::<Obj>()];
    if ok.as_bool() {
        std::thread::sleep(Duration::from_secs(5));
        let _: () = msg_send![&*engine, stop];
    }
    let _: () = msg_send![input,removeTapOnBus:0usize];
    let (frames, peak, rms) = meter.take();
    println!(
        "started={} frames={frames} peak={peak:.7} max_buffer_rms={rms:.7}",
        ok.as_bool()
    );
}
