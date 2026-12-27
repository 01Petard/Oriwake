use super::*;
use island::*;
pub struct Catalog {
    pub view: Obj,
    pub search: Obj,
    pub showing: bool,
    models: Vec<String>,
    hits: Vec<usize>,
    start: usize,
    rows: Vec<(Obj, Obj, Obj)>,
    count: Obj,
    prev: Obj,
    next: Obj,
}
const PAGE: usize = 4;
impl Catalog {
    pub unsafe fn build(w: Obj, d: Obj) -> Self {
        let view = group(w, rect(22., 65., 492., 211.));
        card(view, rect(0., 0., 492., 211.), paper(), 16., true);
        let search = plain(
            view,
            "搜索模型",
            "搜索模型",
            rect(25., 167., 254., 23.),
            false,
        );
        let _: () = msg_send![search,setDelegate:d];
        let count = label(view, "", rect(283., 166., 83., 22.), 12., false);
        center(count);
        let prev = icon(
            view,
            d,
            "上一页",
            22,
            rect(365., 160., 36., 33.),
            "chevron.left",
        );
        let next = icon(
            view,
            d,
            "下一页",
            23,
            rect(404., 160., 36., 33.),
            "chevron.right",
        );
        icon(view, d, "收起列表", 24, rect(446., 160., 36., 33.), "xmark");
        card(view, rect(14., 155., 464., 1.), line(), 0., false);
        let mut rows = vec![];
        for i in 0..PAGE {
            let y = 117. - i as f64 * 36.;
            let bg = card(view, rect(9., y, 474., 35.), wash(), 10., false);
            let row = flat(view, d, "", 100 + i as isize, rect(21., y, 422., 35.));
            let _: () = msg_send![row,setAlignment:0isize];
            let cell: Obj = msg_send![row, cell];
            let _: () = msg_send![cell,setLineBreakMode:4usize];
            let check = icon(
                view,
                d,
                "选中",
                100 + i as isize,
                rect(443., y, 34., 35.),
                "checkmark",
            );
            rows.push((row, bg, check));
        }
        hide(view, true);
        Self {
            view,
            search,
            showing: false,
            models: vec![],
            hits: vec![],
            start: 0,
            rows,
            count,
            prev,
            next,
        }
    }
    pub unsafe fn dismiss(&mut self) {
        hide(self.view, true);
        self.showing = false;
        self.models.clear();
        self.hits.clear();
        set(self.search, "");
    }
    pub unsafe fn show(&mut self, items: Vec<String>, selected: &str) {
        self.dismiss();
        self.models = items;
        self.showing = true;
        self.hits = (0..self.models.len()).collect();
        self.start = self.models.iter().position(|m| m == selected).unwrap_or(0) / PAGE * PAGE;
        self.paint(selected);
        hide(self.view, false);
    }
    pub unsafe fn filter(&mut self, selected: &str) {
        let q = text(self.search).trim().to_lowercase();
        self.hits = self
            .models
            .iter()
            .enumerate()
            .filter_map(|(i, m)| m.to_lowercase().contains(&q).then_some(i))
            .collect();
        self.start = 0;
        self.paint(selected)
    }
    pub unsafe fn page(&mut self, next: bool, selected: &str) {
        if next && self.start + PAGE < self.hits.len() {
            self.start += PAGE
        }
        if !next {
            self.start = self.start.saturating_sub(PAGE)
        }
        self.paint(selected)
    }
    pub unsafe fn choose(&self, index: usize, model: Obj) {
        if let Some(&i) = self.hits.get(self.start + index) {
            set(model, &self.models[i]);
            self.paint(&self.models[i]);
        }
    }
    pub unsafe fn paint(&self, selected: &str) {
        let total = self.hits.len();
        set(
            self.count,
            &if total == 0 {
                "无匹配".into()
            } else {
                format!("{} / {} 页", self.start / PAGE + 1, total.div_ceil(PAGE))
            },
        );
        let _: () = msg_send![self.prev,setEnabled:Bool::new(self.start>0)];
        let _: () = msg_send![self.next,setEnabled:Bool::new(self.start+PAGE<total)];
        for (j, &(row, bg, check)) in self.rows.iter().enumerate() {
            let name = self
                .hits
                .get(j + self.start)
                .map(|&i| self.models[i].as_str());
            hide(row, name.is_none());
            hide(bg, name != Some(selected));
            hide(check, name != Some(selected));
            if let Some(name) = name {
                let _: () = msg_send![row,setTitle:&*ns(name)];
                let _: () = msg_send![row,setToolTip:&*ns(name)];
                let _: () = msg_send![row,setAccessibilityLabel:&*ns(name)];
                let _: () = msg_send![row,setAccessibilitySelected:Bool::new(name==selected)];
                typeface(row, 14., if name == selected { 0.40 } else { 0. });
            }
        }
    }
}
