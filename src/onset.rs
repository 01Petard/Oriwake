// A short acoustic onset can pause TTS. Only transcription may start a new turn.
// Keep a 10 ms analysis window across buffer boundaries, with no heap allocation.
#[derive(Default)]
pub struct Onset {
    energy: f64,
    samples: usize,
    floor: f64,
    loud: u8,
    quiet: u8,
    latched: bool,
}
impl Onset {
    pub fn feed(&mut self, input: &[f32], rate: f64) -> bool {
        let width = (rate / 100.).round() as usize;
        if width == 0 {
            return false;
        }
        let mut triggered = false;
        for &sample in input {
            if !sample.is_finite() {
                *self = Self::default();
                continue;
            }
            self.energy += f64::from(sample).powi(2);
            self.samples += 1;
            if self.samples < width {
                continue;
            }
            let rms = (self.energy / self.samples as f64).sqrt();
            self.energy = 0.;
            self.samples = 0;
            if rms > (self.floor * 3.).max(0.018) {
                self.quiet = 0;
                self.loud = self.loud.saturating_add(1);
                if self.loud >= 4 && !self.latched {
                    triggered = true;
                    self.latched = true;
                }
            } else {
                self.floor = self.floor * 0.94 + rms * 0.06;
                self.loud = 0;
                self.quiet = self.quiet.saturating_add(1);
                if self.quiet >= 12 {
                    self.latched = false
                }
            }
        }
        triggered
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn onset_across_packets() {
        for rate in [16000, 44100, 48000, 96000] {
            for packet in [128, 512, 1024, 2048] {
                let mut detector = Onset::default();
                let mut total = 0;
                let signal = (0..rate / 2)
                    .map(|i| 0.1 * (i as f32 * 0.1).sin())
                    .collect::<Vec<_>>();
                let mut alerts = 0;
                for part in signal.chunks(packet) {
                    total += part.len();
                    if detector.feed(part, rate as f64) {
                        assert!((rate / 25..rate / 25 + packet).contains(&total));
                        alerts += 1
                    }
                }
                assert_eq!(alerts, 1);
            }
        }
    }
    #[test]
    fn rearm_after_silence() {
        let mut d = Onset::default();
        for _ in 0..200 {
            assert!(!d.feed(&[0.004; 1920], 16000.));
            assert!(d.feed(&[0.1; 640], 16000.));
            assert!(!d.feed(&[0.1; 640], 16000.));
        }
    }
    #[test]
    fn ignore_short_clicks() {
        let mut d = Onset::default();
        for _ in 0..200 {
            assert!(!d.feed(&[0.005; 3200], 16000.));
            assert!(!d.feed(&[0.75; 320], 16000.));
            assert!(!d.feed(&[0.0; 160], 16000.));
        }
    }
}
