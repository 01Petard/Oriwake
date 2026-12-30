// [INPUT]: 系统粘贴板内容。
// [OUTPUT]: 在临时写入结束后恢复粘贴板。
// [POS]: 由 native/controls.rs 装配。
// [PROTOCOL]: Update this header on change, then check AGENTS.md

//! Preserve all clipboard representations and yield to concurrent user writes.
use super::*;

pub(super) struct Lease {
    board: Obj,
    saved: Retained<AnyObject>,
    snapshot_count: isize,
    owned: Option<isize>,
}
impl Lease {
    pub(super) unsafe fn acquire(board: Obj) -> Result<Self, String> {
        let before: isize = msg_send![board, changeCount];
        let saved: Retained<AnyObject> = msg_send![class!(NSMutableArray), new];
        let items: Obj = msg_send![board, pasteboardItems];
        let count: usize = if items.is_null() { 0 } else { msg_send![items, count] };
        if count > 128 {
            return Err("剪贴板项目过多，本次未粘贴".into());
        }
        let mut bytes = 0usize;
        for i in 0..count {
            let item: Obj = msg_send![items,objectAtIndex:i];
            let types: Obj = msg_send![item, types];
            if types.is_null() {
                return Err("无法完整保存剪贴板，本次未粘贴".into());
            }
            let len: usize = msg_send![types, count];
            if len > 64 {
                return Err("剪贴板格式过多，本次未粘贴".into());
            }
            let copy: Retained<AnyObject> = msg_send![class!(NSPasteboardItem), new];
            for j in 0..len {
                let ty: Obj = msg_send![types,objectAtIndex:j];
                let data: Obj = msg_send![item,dataForType:ty];
                if data.is_null() {
                    return Err("剪贴板有暂不可读取的格式，本次未粘贴".into());
                }
                let size: usize = msg_send![data, length];
                bytes = bytes.saturating_add(size);
                if bytes > 32_000_000 {
                    return Err("剪贴板内容过大，本次未粘贴".into());
                }
                let ok: Bool = msg_send![&*copy,setData:data,forType:ty];
                if !ok.as_bool() {
                    return Err("无法保存剪贴板格式，本次未粘贴".into());
                }
            }
            let _: () = msg_send![&*saved,addObject:&*copy];
        }
        let after: isize = msg_send![board, changeCount];
        if before != after {
            return Err("保存期间剪贴板已变化，本次未粘贴".into());
        }
        Ok(Self {
            board,
            saved,
            snapshot_count: after,
            owned: None,
        })
    }
    pub(super) unsafe fn put(&mut self, text: &str) -> Result<(), String> {
        let current: isize = msg_send![self.board, changeCount];
        if current != self.snapshot_count {
            return Err("剪贴板已被更新，本次未粘贴".into());
        }
        let count: isize = msg_send![self.board, clearContents];
        self.owned = Some(count);
        let ok: Bool = msg_send![self.board,setString:&*ns(text),forType:&*ns("public.utf8-plain-text")];
        self.owned = Some(msg_send![self.board, changeCount]);
        if !ok.as_bool() {
            return Err("无法写入剪贴板，未提交粘贴".into());
        }
        Ok(())
    }
    pub(super) unsafe fn restore(&mut self) -> Result<(), String> {
        let Some(owned) = self.owned.take() else {
            return Ok(());
        };
        let current: isize = msg_send![self.board, changeCount];
        if current != owned {
            return Ok(());
        } // A newer user clipboard wins.
        let _: isize = msg_send![self.board, clearContents];
        let count: usize = msg_send![&*self.saved, count];
        if count > 0 {
            let ok: Bool = msg_send![self.board,writeObjects:&*self.saved];
            if !ok.as_bool() {
                return Err("输入可能已提交，但剪贴板恢复失败；请核对，不要重复输入".into());
            }
        }
        Ok(())
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let _ = unsafe { self.restore() };
    }
}

// Uses an isolated named pasteboard, never the user's general clipboard.
pub(in crate::native) unsafe fn check() {
    let board: Obj = msg_send![class!(NSPasteboard), pasteboardWithUniqueName];
    let ty = ns("cn.wali.clipboard-fixture");
    let payload = b"binary\0fixture";
    let data: Obj = msg_send![class!(NSData),dataWithBytes:payload.as_ptr().cast::<c_void>(),length:payload.len()];
    let _: isize = msg_send![board, clearContents];
    let ok: Bool = msg_send![board,setData:data,forType:&*ty];
    assert!(ok.as_bool());
    let ok: Bool = msg_send![board,setString:&*ns("original text"),forType:&*ns("public.utf8-plain-text")];
    assert!(ok.as_bool());
    {
        let mut lease = Lease::acquire(board).unwrap();
        lease.put("agent text").unwrap();
        lease.restore().unwrap();
    }
    let restored: Obj = msg_send![board,dataForType:&*ty];
    assert!(!restored.is_null());
    let same: Bool = msg_send![restored,isEqualToData:data];
    assert!(same.as_bool());
    let value: *const NSString = msg_send![board,stringForType:&*ns("public.utf8-plain-text")];
    assert_eq!((*value).to_string(), "original text");
    {
        let mut lease = Lease::acquire(board).unwrap();
        let _: isize = msg_send![board, clearContents];
        let _: Bool = msg_send![board,setString:&*ns("changed before put"),forType:&*ns("public.utf8-plain-text")];
        assert!(lease.put("must not overwrite").is_err());
    }
    {
        let mut lease = Lease::acquire(board).unwrap();
        lease.put("agent text").unwrap();
        let _: isize = msg_send![board, clearContents];
        let _: Bool = msg_send![board,setString:&*ns("new user value"),forType:&*ns("public.utf8-plain-text")];
        lease.restore().unwrap();
    }
    let value: *const NSString = msg_send![board,stringForType:&*ns("public.utf8-plain-text")];
    assert_eq!((*value).to_string(), "new user value");
    let _: () = msg_send![board, releaseGlobally];
    println!("clipboard check: binary formats preserved and newer clipboard retained");
}
