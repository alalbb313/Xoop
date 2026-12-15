//! Optional Mission Control bridge used by Loop on macOS 14+. Resolve
//! selectors at runtime so older releases can still run the rest of the app.
use crate::{
    config::Config,
    platform::{Screen, Target},
};
use anyhow::{Context, Result, bail, ensure};
use objc2::{
    AnyThread, msg_send,
    rc::{Allocated, Retained},
    runtime::{AnyClass, AnyObject, Sel},
    sel,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSUserDefaults};
use std::ffi::CStr;

pub fn reserve_stage_strip(cfg: &Config, screens: &mut [Screen]) {
    if !cfg.respect_stage_manager || cfg.stage_strip == 0 {
        return;
    }
    let suite = |name| {
        NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&NSString::from_str(name)))
    };
    let Some(wm) = suite("com.apple.WindowManager") else {
        return;
    };
    if !wm.boolForKey(&NSString::from_str("GloballyEnabled"))
        || wm.boolForKey(&NSString::from_str("AutoHide"))
    {
        return;
    }
    let right = suite("com.apple.dock")
        .and_then(|d| d.stringForKey(&NSString::from_str("orientation")))
        .is_some_and(|s| s.to_string() == "left");
    for s in screens {
        let w = (cfg.stage_strip as f32).min(s.work.w / 2.);
        if !right {
            s.work.x += w
        }
        s.work.w -= w;
    }
}

type Object = Retained<AnyObject>;

fn operation(class: &CStr, init: Sel) -> Result<Allocated<AnyObject>> {
    let cls = AnyClass::get(class).context("此系统不提供调度中心空间接口")?;
    ensure!(
        cls.instance_method(init).is_some()
            && cls
                .instance_method(sel!(performWithWMBridgeDelegate))
                .is_some(),
        "空间接口版本不兼容"
    );
    // SAFETY: allocation is consumed by the checked initializer in the caller.
    Ok(unsafe { msg_send![cls, alloc] })
}
fn perform(obj: Option<Object>) -> Result<Option<Object>> {
    let op = obj.context("无法创建空间任务")?;
    // SAFETY: operation checked this selector on the actual class.
    Ok(unsafe { msg_send![&*op, performWithWMBridgeDelegate] })
}
fn values(result: Option<Object>, key: &str) -> Result<Retained<NSArray>> {
    let obj = result.context("系统未返回空间列表")?;
    let key = NSString::from_str(key);
    // SAFETY: query only the property-list fields of the known bridge result.
    let value: Option<Object> = unsafe { msg_send![&*obj,valueForKey:&*key] };
    value
        .and_then(|v| v.downcast::<NSArray>().ok())
        .context("空间列表格式不兼容")
}
fn current(ids: &NSArray<NSNumber>) -> Result<u64> {
    let obj = operation(
        c"SLSBridgedCopySpacesForWindowsOperation",
        sel!(initWithOptions:windows:),
    )?;
    // SAFETY: the managed-space mask is a 32-bit integer, 7 selects all managed spaces.
    let result = perform(unsafe { msg_send![obj,initWithOptions:7i32,windows:ids] })?;
    let numbers = values(result, "numbers")?;
    ensure!(numbers.count() > 0, "当前窗口没有所属空间");
    Ok(numbers
        .objectAtIndex(0)
        .downcast::<NSNumber>()
        .ok()
        .context("没有空间编号")?
        .unsignedLongLongValue())
}

fn destination(id: u64, requested: i32) -> Result<u64> {
    let obj = operation(c"SLSBridgedCopyManagedDisplaySpacesOperation", sel!(init))?;
    let result = perform(unsafe { msg_send![obj, init] })?;
    let displays = values(result, "propertyListArray")?;
    for i in 0..displays.count() {
        let Ok(display) = displays.objectAtIndex(i).downcast::<NSDictionary>() else {
            continue;
        };
        let Some(spaces) = display
            .objectForKey(&NSString::from_str("Spaces"))
            .and_then(|v| v.downcast::<NSArray>().ok())
        else {
            continue;
        };
        let mut desktops = vec![];
        for j in 0..spaces.count() {
            let Ok(s) = spaces.objectAtIndex(j).downcast::<NSDictionary>() else {
                continue;
            };
            let number = |key| {
                s.objectForKey(&NSString::from_str(key))
                    .and_then(|v| v.downcast::<NSNumber>().ok())
                    .map(|n| n.unsignedLongLongValue())
            };
            if number("type") == Some(0)
                && let Some(n) = number("id64")
            {
                desktops.push(n);
            }
        }
        if let Some(idx) = desktops.iter().position(|&n| n == id) {
            let next = match requested {
                -1 => idx.checked_sub(1),
                0 => Some(idx + 1),
                n => Some((n - 1) as usize),
            };
            return next
                .and_then(|i| desktops.get(i).copied())
                .context("该显示器上没有目标空间");
        }
    }
    bail!("窗口不在普通桌面空间")
}

pub fn move_space(t: &Target, space: i32) -> Result<()> {
    let ids = NSArray::from_retained_slice(&[NSNumber::numberWithUnsignedInt(t.window_id()?)]);
    let start = current(&ids)?;
    let dest = destination(start, space)?;
    if start == dest {
        return Ok(());
    }
    let obj = operation(
        c"SLSBridgedMoveWindowsToManagedSpaceOperation",
        sel!(initWithWindows:spaceID:),
    )?;
    // SAFETY: the original API expects an NSArray of window numbers and a u64 space ID.
    perform(unsafe { msg_send![obj,initWithWindows:&*ids,spaceID:dest] })?;
    ensure!(current(&ids)? == dest, "系统未确认窗口已移到目标空间");
    Ok(())
}
