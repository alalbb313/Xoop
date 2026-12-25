use super::*;
use crate::desktop::{DEFAULT_PING_HOST, normalize_ping_host};
use cpui::Key;

#[derive(Default)]
pub(super) struct Editor {
    draft: Option<String>,
    invalid: bool,
}

impl ToolUi {
    pub(in crate::app::settings) fn editing_ping(&self) -> bool {
        self.ping.draft.is_some()
    }
}

impl Settings {
    // Keep partially typed host names out of the saved settings and the
    // network worker. Hiding the settings window can skip its final frame.
    pub(in crate::app::settings) fn finish_ping_edit(&mut self, cx: &mut Cx) {
        let Some(text) = self.ui.tools.ping.draft.take() else {
            return;
        };
        let host = normalize_ping_host(&text);
        self.ui.tools.ping.invalid = host.is_none();
        if let Some(host) = host
            && self.cfg.ping_host != host
        {
            self.cfg.ping_host = host;
            self.save(cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn ping_address_row(&self, cx: &mut Cx) -> Div {
        let editor = &self.ui.tools.ping;
        let mut text = editor.draft.as_ref().unwrap_or(&self.cfg.ping_host).clone();
        let editing = editor.draft.is_some();
        let owner = cx.weak_entity();
        let mut app = cx.clone();
        let input = widget(move |ui, _| {
            let field = ui.key("speed-ping-host", |ui| {
                ui.text_input(&mut text)
                    .placeholder(DEFAULT_PING_HOST)
                    .max_length(512)
                    .w_fill()
                    .response()
            });
            let focused = field.focused() && ui.window_focused();
            if !editing && !focused && !field.changed() {
                return;
            }
            if field.double_clicked() {
                ui.select_text(&field, 0..text.len());
            }
            let composing = !ui.input().preedit.is_empty();
            let cancel = !composing && ui.take_key(Key::Escape);
            let submit = !composing && (field.submitted() || ui.take_key(Key::Enter));
            let _ = owner.update(&mut app, |s, cx| {
                // Pointer callbacks run before native widgets. An outside
                // click may already have committed this field or changed pages.
                if s.page != DesktopTools
                    || s.ui.tools.tab != Tab::Taskbar
                    || (editing && !s.ui.tools.editing_ping())
                {
                    if field.focused() {
                        ui.clear_focus();
                    }
                    return;
                }
                if cancel {
                    s.ui.tools.ping = Editor::default();
                    ui.clear_focus();
                    cx.notify();
                    return;
                }
                if !editing {
                    s.ui.typing = None;
                    s.ui.query.clear();
                }
                if submit && normalize_ping_host(&text).is_none() {
                    s.ui.tools.ping.draft = Some(text);
                    s.ui.tools.ping.invalid = true;
                    ui.focus(&field);
                    cx.notify();
                    return;
                }
                if field.changed() && s.ui.tools.ping.invalid {
                    s.ui.tools.ping.invalid = false;
                    cx.notify();
                }
                s.ui.tools.ping.draft = Some(text);
                if submit || !focused {
                    s.finish_ping_edit(cx);
                    if field.focused() {
                        ui.clear_focus();
                    }
                }
            });
        })
        .w(px(190.))
        .h(px(32.))
        .cursor_text()
        .on_mouse_down_out(cx.listener(|s, _, _, cx| s.finish_ping_edit(cx)));
        let row = self
            .row()
            .gap(px(8.))
            .child(div().min_w_0().flex_1().child(tr("Ping 地址")))
            .child(input);
        stack().child(row).when(editor.invalid, |d| {
            d.child(
                self.caption(tr("请输入域名或 IP 地址"))
                    .text_color(self.tone(0xb42318, 0xff968c))
                    .mx(px(12.))
                    .pb(px(6.)),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::visual_tests::{TestView, click};
    use async_executor::LocalExecutor;
    use cpui::{Context, Offscreen, Shortcut, Theme};
    use std::rc::Rc;

    #[test]
    fn ping_address_commits_on_enter_and_blur_without_toggling_speed() {
        let owner = Settings::test_window(Config {
            inspector: false,
            ..Config::default()
        });
        let executor = Rc::new(LocalExecutor::new());
        let mut client = TestView {
            owner: owner.clone(),
            cx: App::new(&owner, &executor),
            view: Surface::default(),
        };
        owner.borrow_mut().show_desktop_tools(&mut client.cx);
        owner.borrow_mut().select_tool_tab(Tab::Taskbar);
        let mut ctx = Context::new(Theme::light());
        let mut frame = Offscreen::new(RAIL, 570., 1.).unwrap();
        ctx.frame(&mut frame, &mut client);
        let row_y = if cfg!(windows) { 238. } else { 170. };
        click(&mut ctx, &mut frame, &mut client, 490., row_y);
        assert!(owner.borrow().ui.tools.editing_ping());
        ctx.input.push_shortcut(Shortcut::command('a'));
        ctx.frame(&mut frame, &mut client);
        ctx.input.push_shortcut(Shortcut::command('v'));
        ctx.input.text = "192.168.1.".into();
        ctx.frame(&mut frame, &mut client);
        assert_eq!(owner.borrow().cfg.ping_host, DEFAULT_PING_HOST);
        ctx.input.text.push('1');
        ctx.input.push_shortcut(Shortcut::new(Key::Enter));
        ctx.frame(&mut frame, &mut client);
        assert_eq!(owner.borrow().cfg.ping_host, "192.168.1.1");
        assert!(!owner.borrow().ui.tools.editing_ping());
        click(&mut ctx, &mut frame, &mut client, 490., row_y);
        ctx.input.push_shortcut(Shortcut::command('a'));
        ctx.frame(&mut frame, &mut client);
        ctx.input.text = "example.com".into();
        ctx.frame(&mut frame, &mut client);
        assert_eq!(owner.borrow().cfg.ping_host, "192.168.1.1");
        click(&mut ctx, &mut frame, &mut client, 312., row_y);
        let s = owner.borrow();
        assert_eq!(s.cfg.ping_host, "example.com");
        assert!(!s.ui.tools.editing_ping());
        assert!(!s.cfg.tools.show_speed && !s.cfg.tools.taskbar);
    }

    #[test]
    fn hiding_settings_preserves_last_valid_host_and_blank_restores_default() {
        let owner = Settings::test_window(Config {
            ping_host: "example.com".into(),
            ..Config::default()
        });
        let executor = Rc::new(LocalExecutor::new());
        let mut cx = App::new(&owner, &executor);
        let mut s = owner.borrow_mut();
        s.ui.tools.ping.draft = Some("not a host".into());
        s.finish_window_input(&mut cx);
        assert!(s.ui.tools.ping.invalid);
        assert_eq!(s.cfg.ping_host, "example.com");
        s.ui.tools.ping.draft = Some("   ".into());
        s.finish_window_input(&mut cx);
        assert!(!s.ui.tools.ping.invalid && !s.ui.tools.editing_ping());
        assert_eq!(s.cfg.ping_host, DEFAULT_PING_HOST);
    }
}
