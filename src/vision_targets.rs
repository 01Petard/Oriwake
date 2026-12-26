// General visual target tracking: converts OCR regions into screen
// coordinates, keeps the identity of the located target across moves and
// occlusion, and refuses clicks whose coordinates no longer belong to the
// current target. Pure geometry and state; the native check supplies real
// screenshots and real clicks.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
    pub fn center(&self) -> (f64, f64) {
        (self.x + self.width / 2., self.y + self.height / 2.)
    }
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x <= self.x + self.width && y >= self.y && y <= self.y + self.height
    }
    pub fn overlaps(&self, other: &Rect) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }
    pub fn inset(&self, dx: f64, dy: f64) -> Rect {
        Rect::new(
            self.x + dx,
            self.y + dy,
            (self.width - 2. * dx).max(0.),
            (self.height - 2. * dy).max(0.),
        )
    }
}

/// A display in global screen points (origin top-left, primary display at
/// 0,0; secondary displays may sit left/right with negative or positive x).
#[derive(Clone, Debug, PartialEq)]
pub struct Display {
    pub id: u32,
    pub frame: Rect,
    pub scale: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Screens {
    pub displays: Vec<Display>,
}

impl Screens {
    pub fn main_only(width: f64, height: f64) -> Self {
        Self {
            displays: vec![Display {
                id: 1,
                frame: Rect::new(0., 0., width, height),
                scale: 1.,
            }],
        }
    }
    /// Which display contains the window center, and where the window sits
    /// relative to it.
    pub fn display_for(&self, window: &Rect) -> Option<&Display> {
        let (cx, cy) = window.center();
        self.displays
            .iter()
            .find(|display| display.frame.contains(cx, cy))
    }
    /// Convert a screenshot-normalized OCR box (origin bottom-left, relative
    /// to the captured display) into global screen points.
    pub fn region_to_screen(&self, display: u32, region: Rect) -> Option<Rect> {
        let display = self.displays.iter().find(|d| d.id == display)?;
        let frame = display.frame;
        let x = frame.x + region.x * frame.width;
        let y = frame.y + (1. - region.y - region.height) * frame.height;
        Some(Rect::new(
            x,
            y,
            region.width * frame.width,
            region.height * frame.height,
        ))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OcrRegion {
    pub text: String,
    pub normalized: Rect,
    pub confidence: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VisionSource {
    Accessibility,
    Ocr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub label: String,
    pub frame: Rect,
    pub window_title: String,
    pub window_frame: Rect,
    pub display: u32,
    pub source: VisionSource,
    pub generation: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Relocation {
    Same,
    Moved { from: Rect, to: Rect },
    Occluded,
    Missing,
    Ambiguous(usize),
    WindowGone,
    WrongWindow,
}

impl Relocation {
    pub fn label(&self) -> String {
        match self {
            Relocation::Same => "目标仍在原位置".into(),
            Relocation::Moved { .. } => "目标已移动，旧坐标失效".into(),
            Relocation::Occluded => "目标被遮挡，未定位".into(),
            Relocation::Missing => "未找到目标".into(),
            Relocation::Ambiguous(n) => format!("找到 {n} 个同名目标，无法唯一确定"),
            Relocation::WindowGone => "目标窗口已不存在".into(),
            Relocation::WrongWindow => "当前窗口与目标窗口不符".into(),
        }
    }
}

pub struct Tracker {
    current: Option<Target>,
    generation: u64,
    window_title: String,
    last_relocation: Option<Relocation>,
}

impl Tracker {
    pub fn new(window_title: &str) -> Self {
        Self {
            current: None,
            generation: 0,
            window_title: window_title.to_owned(),
            last_relocation: None,
        }
    }

    pub fn current(&self) -> Option<&Target> {
        self.current.as_ref()
    }

    pub fn last_relocation(&self) -> Option<&Relocation> {
        self.last_relocation.as_ref()
    }

    /// Locate a unique OCR label within the target window bounds. Regions
    /// outside the window (toolbars, background windows) are ignored.
    pub fn locate(
        &mut self,
        label: &str,
        screens: &Screens,
        display: u32,
        window_title: &str,
        window_frame: Rect,
        regions: &[OcrRegion],
    ) -> Result<&Target, Relocation> {
        if window_title != self.window_title {
            self.last_relocation = Some(Relocation::WrongWindow);
            return Err(Relocation::WrongWindow);
        }
        let Some(display_def) = screens.displays.iter().find(|d| d.id == display) else {
            self.last_relocation = Some(Relocation::WindowGone);
            return Err(Relocation::WindowGone);
        };
        let mut hits: Vec<Rect> = regions
            .iter()
            .filter(|region| region.text.contains(label))
            .filter_map(|region| screens.region_to_screen(display, region.normalized))
            .filter(|rect| rect.overlaps(&window_frame) && window_frame.inset(2., 2.).contains(rect.center().0, rect.center().1))
            .collect();
        // Merge duplicated OCR lines of the same on-screen text into one hit.
        hits.sort_by(|a, b| a.x.total_cmp(&b.x));
        let mut merged: Vec<Rect> = Vec::new();
        for hit in hits {
            if let Some(last) = merged.last_mut()
                && last.overlaps(&hit)
            {
                continue;
            }
            merged.push(hit);
        }
        match merged.len() {
            0 => {
                let relocation = if self.current.is_some() {
                    Relocation::Occluded
                } else {
                    Relocation::Missing
                };
                self.current = None;
                self.last_relocation = Some(relocation.clone());
                Err(relocation)
            }
            1 => {
                let frame = merged[0];
                let previous = self.current.as_ref().map(|t| t.frame);
                let relocation = match previous {
                    Some(from) if (from.x - frame.x).abs() < 1. && (from.y - frame.y).abs() < 1. => {
                        Relocation::Same
                    }
                    Some(from) => {
                        self.generation += 1;
                        Relocation::Moved { from, to: frame }
                    }
                    None => Relocation::Same,
                };
                self.current = Some(Target {
                    label: label.to_owned(),
                    frame,
                    window_title: window_title.to_owned(),
                    window_frame,
                    display: display_def.id,
                    source: VisionSource::Ocr,
                    generation: self.generation,
                });
                self.last_relocation = Some(relocation.clone());
                Ok(self.current.as_ref().unwrap())
            }
            count => {
                let relocation = Relocation::Ambiguous(count);
                self.current = None;
                self.last_relocation = Some(relocation.clone());
                Err(relocation)
            }
        }
    }

    /// The target window moved; coordinates recorded on the old display or
    /// window frame are no longer valid until located again.
    pub fn window_changed(&mut self, title: &str, frame: Rect) {
        if title != self.window_title {
            self.window_title = title.to_owned();
            self.current = None;
            self.last_relocation = Some(Relocation::WrongWindow);
        } else if self
            .current
            .as_ref()
            .is_some_and(|target| target.window_frame != frame)
        {
            self.generation += 1;
            self.current = None;
            self.last_relocation = Some(Relocation::WindowGone);
        }
    }

    /// Authorize a click at `point` only when it lies inside the last located
    /// target of the current generation. An old coordinate after movement,
    /// occlusion or a window change is refused before dispatch.
    pub fn click_point(&self, point: (f64, f64)) -> Result<(), String> {
        let Some(target) = &self.current else {
            return Err(format!(
                "尚未定位到可见目标（{}）",
                self.last_relocation
                    .as_ref()
                    .map(Relocation::label)
                    .unwrap_or_else(|| "无观察".into())
            ));
        };
        if target.generation != self.generation {
            return Err("目标代次已变化，旧坐标失效".into());
        }
        if target.frame.inset(2., 2.).contains(point.0, point.1) {
            Ok(())
        } else {
            Err(format!(
                "点击坐标 ({:.1}, {:.1}) 已不在目标范围（当前目标中心 {:.1}, {:.1}），拒绝旧坐标",
                point.0,
                point.1,
                target.frame.center().0,
                target.frame.center().1
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screens_two() -> Screens {
        Screens {
            displays: vec![
                Display {
                    id: 1,
                    frame: Rect::new(0., 0., 1440., 900.),
                    scale: 2.,
                },
                Display {
                    id: 2,
                    frame: Rect::new(1440., 0., 1920., 1080.),
                    scale: 1.,
                },
            ],
        }
    }

    fn region(text: &str, x: f64, y: f64, w: f64, h: f64) -> OcrRegion {
        OcrRegion {
            text: text.into(),
            normalized: Rect::new(x, y, w, h),
            confidence: 0.9,
        }
    }

    #[test]
    fn maps_normalized_ocr_boxes_to_global_screen_coordinates() {
        let screens = screens_two();
        // 25% from left, 10% from top of second display, 20%x5% box.
        let rect = screens
            .region_to_screen(2, Rect::new(0.25, 0.85, 0.2, 0.05))
            .unwrap();
        assert!((rect.x - (1440. + 480.)).abs() < 0.01);
        assert!((rect.y - 108.).abs() < 0.01);
        assert!((rect.width - 384.).abs() < 0.01);
        assert!((rect.height - 54.).abs() < 0.01);
    }

    #[test]
    fn locates_unique_target_and_rejects_ambiguous_or_outside_window() {
        let screens = screens_two();
        let window = Rect::new(1440. + 100., 100., 800., 600.);
        let regions = vec![
            region("移动目标", 0.256, 0.85, 0.1, 0.04),
            region("工具栏", 0.0, 0.98, 0.2, 0.04),
        ];
        let mut tracker = Tracker::new("WALI 视觉夹具 dynamic");
        let target = tracker
            .locate("移动目标", &screens, 2, "WALI 视觉夹具 dynamic", window, &regions)
            .unwrap()
            .clone();
        assert_eq!(target.display, 2);
        assert!(tracker.click_point(target.frame.center()).is_ok());
        let duplicated = vec![
            regions[0].clone(),
            region("移动目标", 0.36, 0.85, 0.1, 0.04),
        ];
        assert_eq!(
            tracker.locate("移动目标", &screens, 2, "WALI 视觉夹具 dynamic", window, &duplicated),
            Err(Relocation::Ambiguous(2))
        );
        let wrong_window = tracker.locate(
            "移动目标",
            &screens,
            2,
            "别的窗口",
            window,
            &regions,
        );
        assert_eq!(wrong_window, Err(Relocation::WrongWindow));
    }

    #[test]
    fn movement_invalidates_old_coordinate_and_occlusion_refuses() {
        let screens = screens_two();
        let window = Rect::new(100., 100., 800., 600.);
        let regions = vec![region("移动目标", 0.2, 0.8, 0.15, 0.05)];
        let mut tracker = Tracker::new("WALI 视觉夹具 dynamic");
        let old_frame = tracker
            .locate("移动目标", &screens, 1, "WALI 视觉夹具 dynamic", window, &regions)
            .unwrap()
            .frame;
        let old_center = old_frame.center();
        let moved_regions = vec![region("移动目标", 0.45, 0.8, 0.15, 0.05)];
        let moved = tracker
            .locate("移动目标", &screens, 1, "WALI 视觉夹具 dynamic", window, &moved_regions)
            .unwrap()
            .frame;
        assert!(matches!(tracker.last_relocation(), Some(Relocation::Moved { .. })));
        assert!(tracker.click_point(moved.center()).is_ok());
        assert!(tracker.click_point(old_center).is_err());
        let occluded = tracker.locate(
            "移动目标",
            &screens,
            1,
            "WALI 视觉夹具 dynamic",
            window,
            &[],
        );
        assert_eq!(occluded, Err(Relocation::Occluded));
        assert!(tracker.click_point(moved.center()).is_err());
    }

    #[test]
    fn window_mismatch_or_move_clears_target_until_relocated() {
        let screens = screens_two();
        let window = Rect::new(100., 100., 800., 600.);
        let regions = vec![region("移动目标", 0.2, 0.8, 0.15, 0.05)];
        let mut tracker = Tracker::new("WALI 视觉夹具 dynamic");
        let target = tracker
            .locate("移动目标", &screens, 1, "WALI 视觉夹具 dynamic", window, &regions)
            .unwrap()
            .clone();
        tracker.window_changed("WALI 视觉夹具 dynamic", Rect::new(140., 120., 800., 600.));
        assert!(tracker.click_point(target.frame.center()).is_err());
        tracker.window_changed("另一个窗口", Rect::new(140., 120., 800., 600.));
        assert!(tracker.current().is_none());
        let relisted = tracker.locate(
            "移动目标",
            &screens,
            1,
            "另一个窗口",
            Rect::new(140., 120., 800., 600.),
            &regions,
        );
        assert!(relisted.is_ok());
    }
}
