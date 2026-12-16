use crate::{
    config::{Config, GestureKind, key_label},
    engine::Engine,
    layout::Action,
    platform, workspace,
};
use anyhow::{Context, Result, bail, ensure};
use std::fmt::Write as _;
use url::Url;

#[derive(Default, Debug)]
pub struct Options {
    pub window: Option<u64>,
    pub bundle: Option<String>,
    pub screen: Option<usize>,
    pub dry: bool,
}
impl Options {
    fn insert(&mut self, key: &str, value: &str) -> Result<()> {
        ensure!(!value.is_empty(), "参数 {key} 缺少值");
        match key {
            "windowID" | "--window-id" if self.window.is_none() && self.bundle.is_none() => {
                let id = value.parse::<u64>().context("窗口编号应为正整数")?;
                ensure!(id != 0, "窗口编号从 1 开始");
                self.window = Some(id);
            }
            "bundleID" | "--bundle-id" if self.window.is_none() && self.bundle.is_none() => {
                self.bundle = Some(value.into())
            }
            "screenID" | "--screen-id" if self.screen.is_none() => {
                self.screen = Some(
                    value
                        .parse::<usize>()
                        .context("显示器编号应为正整数")?
                        .checked_sub(1)
                        .context("显示器编号从 1 开始")?,
                );
            }
            _ => bail!("未知、冲突或重复的参数 {key}"),
        }
        Ok(())
    }
    pub fn args(mut args: &[&str]) -> Result<Self> {
        let mut options = Self::default();
        while let Some((&name, rest)) = args.split_first() {
            if name == "--dry-run" && !options.dry {
                options.dry = true;
                args = rest;
                continue;
            }
            ensure!(name.starts_with("--"), "未知选项 {name}");
            let (&value, tail) = rest.split_first().context("命令参数缺少值")?;
            options.insert(name, value)?;
            args = tail;
        }
        Ok(options)
    }
    pub fn target(&self, cfg: &Config) -> Result<platform::Target> {
        if self.window.is_none() && self.bundle.is_none() {
            return platform::capture(cfg.under_pointer);
        }
        if let Some(id) = &self.bundle {
            ensure!(!cfg.excluded(id), "此应用已排除");
        }
        let target = platform::windows()?.into_iter().find(|t| {
            self.window == Some(platform::public_id(t))
                || self
                    .bundle
                    .as_ref()
                    .is_some_and(|id| t.app.eq_ignore_ascii_case(id))
        });
        #[cfg(target_os = "macos")]
        if target.is_none()
            && !self.dry
            && let Some(id) = &self.bundle
        {
            return Err(MissingAppWindow(id.clone()).into());
        }
        target.context("未找到匹配的可见窗口")
    }
}

#[cfg(target_os = "macos")]
#[derive(Debug)]
pub struct MissingAppWindow(pub String);
#[cfg(target_os = "macos")]
impl std::fmt::Display for MissingAppWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} 没有可用的窗口", self.0)
    }
}
#[cfg(target_os = "macos")]
impl std::error::Error for MissingAppWindow {}

fn gesture_id(fingers: u8, kind: GestureKind) -> String {
    format!("{fingers}-{kind:?}").to_lowercase()
}

fn radial_slot(cfg: &Config, name: &str) -> Option<usize> {
    (0..cfg.slot_count()).find(|&i| {
        cfg.direction(i) == name
            || cfg.cycle(i)[0].id() == name
            || name.parse::<usize>() == Ok(i + 1)
    })
}

fn named_binding<'a>(cfg: &'a Config, name: &str) -> Option<&'a crate::config::Binding> {
    let identity = crate::config::chord_identity(name);
    cfg.bindings
        .iter()
        .find(|b| {
            !b.key.is_empty()
                && identity.is_some()
                && identity == crate::config::chord_identity(&b.key)
        })
        .or_else(|| {
            cfg.bindings.iter().find(|b| {
                !b.key.is_empty() && (b.name.as_deref() == Some(name) || b.action.id() == name)
            })
        })
}

pub fn resolve(cfg: &Config, id: &str) -> Result<Action> {
    let Some((kind, name)) = id.split_once(':') else {
        return Action::parse(id).context("未知操作，可执行 xoop list actions");
    };
    ensure!(!name.is_empty(), "需要操作名称");
    let action = match kind {
        "keybind" => named_binding(cfg, name).map(|b| b.action),
        "gesture" => cfg
            .gestures
            .iter()
            .enumerate()
            .find(|(i, g)| {
                gesture_id(g.fingers, g.kind) == name
                    && !cfg.conflict(*i)
                    && g.kind != GestureKind::Radial
            })
            .map(|(_, g)| g.action),
        "radial-menu" => radial_slot(cfg, name).map(|i| cfg.cycle(i)[0]),
        _ => None,
    };
    action.context("没有该名称的可执行绑定")
}

pub fn binding_cycle<'a>(
    cfg: &'a Config,
    id: &str,
    action: Action,
) -> Option<(Option<usize>, &'a [Action])> {
    if action == Action::Cycle
        && let Some(name) = id.strip_prefix("keybind:")
        && let Some(cycle) = named_binding(cfg, name)?.cycle.as_deref()
    {
        return Some((None, cycle));
    }
    if action == Action::Cycle {
        return Some((None, &cfg.custom_cycle));
    }
    if let Some(i) = id
        .strip_prefix("radial-menu:")
        .and_then(|name| radial_slot(cfg, name))
    {
        return Some((Some(i), cfg.cycle(i)));
    }
    if let Some(name) = id.strip_prefix("keybind:") {
        let binding = named_binding(cfg, name)?;
        if let Some(cycle) = binding.cycle.as_deref() {
            let slot = crate::layout::CYCLES
                .iter()
                .position(|c| c.contains(&action));
            return Some((slot, cycle));
        }
        if !crate::gesture::legacy_bindings(cfg) {
            return None;
        }
        for i in [0, 2, 4, 6] {
            let cycle = crate::layout::CYCLES[i];
            if cycle[0] == action {
                return Some((Some(i), cycle));
            }
        }
    }
    None
}

pub fn list(cfg: &Config, kind: &str) -> Result<String> {
    let mut out = String::new();
    match kind {
        "actions" => {
            for a in Action::ALL {
                writeln!(out, "{:26}{}", a.id(), a.label())?;
            }
        }
        "keybinds" => {
            for b in cfg.bindings.iter().filter(|b| !b.key.is_empty()) {
                let mut label = b
                    .key
                    .split('+')
                    .map(|key| key_label(b.key_legend(key)))
                    .collect::<Vec<_>>()
                    .join(" + ");
                if b.left_command {
                    let cmd = key_label("cmd");
                    label = label
                        .replace(&cmd, &format!("左 {cmd}"))
                        .replace('⌃', "Ctrl");
                }
                writeln!(
                    out,
                    "keybind:{}    {}{}    {}",
                    b.key,
                    if b.bypass_trigger_key || cfg.trigger.is_empty() {
                        String::new()
                    } else {
                        format!("{} + ", cfg.trigger_name())
                    },
                    label,
                    b.action.id()
                )?;
            }
        }
        "radial-menu" => {
            for i in 0..cfg.slot_count() {
                let dir = cfg.direction(i);
                writeln!(
                    out,
                    "radial-menu:{}   {dir}  {}",
                    i + 1,
                    cfg.cycle(i)
                        .iter()
                        .map(|a| a.id())
                        .collect::<Vec<_>>()
                        .join(" → ")
                )?;
            }
        }
        "windows" => {
            for t in platform::windows()? {
                writeln!(
                    out,
                    "{}   {}    {:?}",
                    platform::public_id(&t),
                    t.app,
                    t.frame
                )?;
            }
        }
        "apps" => {
            for app in platform::apps()? {
                writeln!(out, "{app}")?;
            }
        }
        "excluded-apps" => {
            for app in &cfg.excluded_apps {
                writeln!(out, "{app}")?;
            }
        }
        "gestures" => {
            for (i, b) in cfg.gestures.iter().enumerate() {
                writeln!(
                    out,
                    "gesture:{}    {} 指 {}   {}    {}    {}",
                    gesture_id(b.fingers, b.kind),
                    b.fingers,
                    b.kind.label(),
                    if b.anywhere && b.fingers > 2 {
                        "任意位置"
                    } else {
                        "仅标题栏"
                    },
                    if b.kind == GestureKind::Radial {
                        "radial-menu"
                    } else {
                        b.action.id()
                    },
                    if cfg.conflict(i) {
                        "冲突"
                    } else if cfg.enable_gestures {
                        "已开启"
                    } else {
                        "已关闭"
                    }
                )?;
            }
        }
        "screens" => {
            let mut screens = platform::screens()?;
            workspace::sort_screens(&mut screens, cfg.screen_order == 1);
            for (i, s) in screens.iter().enumerate() {
                writeln!(out, "{}   {:?}", i + 1, s.work)?;
            }
        }
        _ => bail!("未知列表，可执行 xoop help"),
    }
    Ok(out)
}

pub fn execute(cfg: &Config, host: Option<&mut Engine>, args: &[&str]) -> Result<String> {
    match args {
        ["list", kind] => list(cfg, kind),
        ["run", id, options @ ..] => run(cfg, host, id, Options::args(options)?),
        [raw] if raw.starts_with("xoop://") || raw.starts_with("loop://") => url(cfg, host, raw),
        _ => bail!("仅支持 list 和 run 命令"),
    }
}

fn run(cfg: &Config, host: Option<&mut Engine>, id: &str, options: Options) -> Result<String> {
    ensure!(cfg.enabled || options.dry, "Xoop 已停用");
    let action = resolve(cfg, id)?;
    ensure!(action != Action::NoAction, "未绑定操作");
    let cycle = binding_cycle(cfg, id, action);
    let binding_index = id
        .strip_prefix("keybind:")
        .and_then(|name| named_binding(cfg, name))
        .and_then(|b| cfg.bindings.iter().position(|v| std::ptr::eq(v, b)));
    let first = match cycle {
        Some((_, c)) => *c.first().context("循环内没有操作")?,
        None => action,
    };
    ensure!(
        !first.changes_screen() || options.screen.is_none(),
        "切换显示器操作无法指定显示器编号"
    );
    if let Some(engine) = host {
        return engine.run_command(cfg, action, cycle, binding_index, options);
    }
    ensure!(
        !matches!(
            first,
            Action::Stash | Action::Unstash | Action::Undo | Action::Initial
        ),
        "此操作依赖常驻窗口历史，请先启动 Xoop"
    );
    #[cfg(target_os = "windows")]
    ensure!(
        options.dry || first != Action::Fullscreen,
        "请先启动常驻 Xoop 以保留原始窗口样式"
    );
    Engine::default().run_command(cfg, action, cycle, binding_index, options)
}

fn url(cfg: &Config, host: Option<&mut Engine>, raw: &str) -> Result<String> {
    let u = Url::parse(raw)?;
    ensure!(
        matches!(u.scheme(), "xoop" | "loop")
            && u.username().is_empty()
            && u.password().is_none()
            && u.port().is_none()
            && u.fragment().is_none(),
        "无效的 Xoop URL"
    );
    let name = u.path().strip_prefix('/').context("缺少操作路径")?;
    ensure!(!name.contains('/') && !name.is_empty(), "无效的操作路径");
    match u.host_str() {
        Some("list") if u.query().is_none() => list(cfg, name),
        Some("run") => {
            ensure!(cfg.enabled, "Xoop 已停用");
            let mut options = Options::default();
            for (key, value) in u.query_pairs() {
                ensure!(!key.starts_with('-'), "无效的参数");
                options.insert(&key, &value)?;
            }
            run(cfg, host, name, options)
        }
        _ => bail!("仅支持 xoop://list/ 和 xoop://run/"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_conflicts_and_invalid_targets_before_accessing_windows() {
        for raw in [
            "loop://run/left-half?screenID=0",
            "loop://run/maximize?windowID=5&bundleID=A",
            "loop://list/windows?screenID=1",
            "loop://run/other",
            "loop://run/left-half?windowID=1&windowID=2",
        ] {
            assert!(url(&Config::default(), None, raw).is_err());
        }
    }
    #[test]
    fn rejects_dangerous_or_unavailable_remote_requests() {
        let c = Config::default();
        for args in [
            &["--demo"][..],
            &["run", "next-screen", "--screen-id", "1"],
            &["run", "gesture:2-radial"],
            &["run", "undo"],
        ] {
            assert!(execute(&c, None, args).is_err());
        }
        let blocked = Config {
            excluded_apps: vec!["com.example.block".into()],
            ..Config::default()
        };
        let request = Options::args(&["--bundle-id", "com.example.block"]).unwrap();
        assert_eq!(
            request.target(&blocked).err().unwrap().to_string(),
            "此应用已排除"
        );
        let c = Config {
            enabled: false,
            ..c
        };
        assert!(execute(&c, Some(&mut Engine::default()), &["run", "left-half"]).is_err());
    }
    #[test]
    fn named_actions_and_lists() {
        let c = Config::default();
        assert_eq!(resolve(&c, "keybind:left").unwrap(), Action::Left);
        assert_eq!(resolve(&c, "radial-menu:5").unwrap(), Action::Bottom);
        assert!(
            url(&c, None, "loop://list/gestures")
                .unwrap()
                .contains("gesture:2-radial")
        );
        assert_eq!(
            Options::args(&["--screen-id", "1", "--window-id", "42", "--dry-run"])
                .unwrap()
                .window,
            Some(42)
        );
    }
    #[test]
    fn named_cycles_and_chords_follow_the_settings_editor() {
        let mut c = Config::default();
        assert_eq!(resolve(&c, "keybind:up+left").unwrap(), Action::NW);
        let b = c.bindings.iter_mut().find(|b| b.key == "up").unwrap();
        b.name = Some("顶部循环".into());
        b.cycle = Some(vec![Action::Top, Action::Center]);
        let id = "keybind:顶部循环";
        let action = resolve(&c, id).unwrap();
        assert_eq!(action, Action::Top);
        assert_eq!(
            binding_cycle(&c, id, action).unwrap().1,
            [Action::Top, Action::Center]
        );
    }
}
