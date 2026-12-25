//! Each service has a separate account bound to the Windows user via DPAPI.
//! Secrets are never serialized to settings.json, sessions or error messages.
use super::{Ui, tr};
use crate::desktop::{TRANSLATORS, history::store::dpapi, provider_index};
use anyhow::{Result, ensure};
use std::{
    fs,
    io::{Read, Write},
    path::PathBuf,
};

fn path(id: u8) -> Result<PathBuf> {
    ensure!(matches!(id, 1 | 2 | 4 | 5));
    Ok(crate::config::Config::path()?.with_file_name(format!("translation-account-{id}.xoop")))
}
pub(super) fn get(id: u8) -> Option<(String, String)> {
    let mut blob = Vec::new();
    fs::File::open(path(id).ok()?)
        .ok()?
        .take(16385)
        .read_to_end(&mut blob)
        .ok()?;
    if blob.len() > 16384 {
        return None;
    }
    let clear = dpapi::transform(&blob, false).ok()?;
    let (service, key, extra): (u8, String, String) = serde_json::from_slice(&clear).ok()?;
    (service == id && valid(id, &key, &extra)).then_some((key, extra))
}
fn valid(id: u8, key: &str, extra: &str) -> bool {
    if key.is_empty()
        || key.len() > 1024
        || extra.len() > 2048
        || !key.bytes().all(|b| b.is_ascii_graphic())
        || extra.chars().any(char::is_control)
    {
        return false;
    }
    match id {
        1 | 2 => !extra.trim().is_empty(),
        4 => {
            let (region, model) = extra.split_once('|').unwrap_or((extra, ""));
            region
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                && model
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
        }
        5 => extra.is_empty(),
        _ => false,
    }
}
fn store(id: u8, key: &str, extra: &str) -> Result<()> {
    ensure!(valid(id, key, extra));
    let dest = path(id)?;
    let dir = dest.parent().unwrap();
    let data = dpapi::transform(&serde_json::to_vec(&(id, key, extra))?, true)?;
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(&data)?;
    file.as_file().sync_all()?;
    file.persist(dest)?;
    Ok(())
}
fn clear(id: u8) -> Result<()> {
    match fs::remove_file(path(id)?) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err.into()),
        _ => Ok(()),
    }
}
#[derive(Default)]
pub(super) struct Editor {
    id: u8,
    first: String,
    second: String,
    deployment: String,
    status: Option<&'static str>,
}
impl Editor {
    pub(super) fn new(provider: u8) -> Self {
        let id = match provider_index(provider) {
            2 => 2,
            4 => 4,
            5 => 5,
            _ => 1,
        };
        let (first, mut second) = get(id).unwrap_or_default();
        let mut deployment = String::new();
        if id == 4
            && let Some((r, d)) = second.split_once('|')
        {
            deployment = d.to_string();
            second = r.to_string();
        }
        Self {
            id,
            first,
            second,
            deployment,
            status: None,
        }
    }
    fn save(&self) -> Result<()> {
        let mut extra = self.second.trim().to_owned();
        if self.id == 4 && !self.deployment.trim().is_empty() {
            extra.push('|');
            extra.push_str(self.deployment.trim());
        }
        store(self.id, self.first.trim(), &extra)
    }
    pub(super) fn prompt(&mut self) {
        self.status = Some("请先配置翻译服务");
    }
    pub(super) fn saved(&self) -> bool {
        self.status == Some("已保存")
    }

    pub(super) fn ui(&mut self, ui: &mut Ui<'_>) -> bool {
        let mut close = false;
        ui.scroll().fill().gap(6).pr(4).children(|ui| {
            ui.text(tr("翻译服务设置")).text_size(16);
            let mut id = self.id;
            let opts = [1u8, 2, 4, 5].map(|i| (i, tr(TRANSLATORS[i as usize])));
            ui.select(&mut id, &opts).w_fill();
            if id != self.id {
                *self = Self::new(id);
            }
            // Keep each account's input focus and undo buffer separate.
            ui.key(("translation-key", id), |ui| {
                if id <= 2 {
                    ui.text(tr("应用 ID")).text_sm();
                    ui.text_input(&mut self.first).max_length(1024).w_fill();
                    ui.text(tr("应用密钥")).text_sm();
                    ui.text_input(&mut self.second)
                        .password()
                        .max_length(2048)
                        .w_fill();
                } else {
                    ui.text(tr("API 密钥")).text_sm();
                    ui.text_input(&mut self.first)
                        .password()
                        .max_length(1024)
                        .w_fill();
                    if id == 4 {
                        ui.text(tr("区域")).text_sm();
                        ui.text_input(&mut self.second).max_length(128).w_fill();
                        ui.text(tr("部署名称")).text_sm();
                        ui.text_input(&mut self.deployment).max_length(128).w_fill();
                    }
                }
            });
            ui.text(tr(if cfg!(windows) {
                "仅在本机保存，使用当前 Windows 帐户加密。"
            } else {
                "仅在本机加密保存。"
            }))
            .text_sm()
            .muted();
            if let Some(msg) = self.status {
                ui.text(tr(msg)).text_sm();
            }
            ui.row().w_fill().items_center().gap(5).children(|ui| {
                if ui.button(tr("清除凭据")).small().ghost().clicked() {
                    if clear(id).is_ok() {
                        *self = Self {
                            id,
                            status: Some("已清除"),
                            ..Default::default()
                        };
                    } else {
                        self.status = Some("保存失败");
                    }
                }
                ui.spacer();
                close = ui.button(tr("取消")).small().ghost().clicked();
                if ui.button(tr("保存")).small().primary().clicked() {
                    self.status = Some(if self.save().is_ok() {
                        close = true;
                        "已保存"
                    } else {
                        "保存失败"
                    });
                }
            });
        });
        close
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_supported_service_credentials_are_stored() {
        assert!(!valid(1, "id", ""));
        assert!(!valid(2, "id", "x\n"));
        assert!(!valid(3, "key", ""));
        assert!(valid(4, "key", "eastus|model-1"));
        assert!(!valid(4, "key", "eastus|model|other"));
        assert!(!valid(5, "key\r\nHost:other", ""));
        assert!(valid(5, "key", ""));
    }
}
