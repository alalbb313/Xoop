//! Prefer a local Tesseract installation. Only interactive OCR may fetch
//! missing models or the portable LSTM engine. Images stay on a local pipe.
use super::{Asset, installed, node, tool_command};
use anyhow::{Context, Result, ensure};
use image::GrayImage;
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};
mod models;
use models::Model;

type Lines = Vec<(String, [f32; 4])>;
static FETCHING: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn downloading() -> bool {
    FETCHING.load(Ordering::Acquire) != 0
}
struct Fetch;
impl Drop for Fetch {
    fn drop(&mut self) {
        FETCHING.fetch_sub(1, Ordering::Release);
    }
}

// Probe cached assets first. Passive clipboard indexing must neither start a
// download nor block on another user's interactive request if the data is absent.
fn resolve<T>(allow_download: bool, get: impl Fn(bool) -> Result<T>) -> Result<T> {
    match get(false) {
        Err(_) if allow_download => {
            FETCHING.fetch_add(1, Ordering::AcqRel);
            let _progress = Fetch;
            let installed = get(true).context("下载失败，请稍后重试。")?;
            crate::desktop::capture::ocr_assets_updated();
            Ok(installed)
        }
        result => result,
    }
}

fn language_list(executable: &Path) -> String {
    tool_command(executable)
        .arg("--list-langs")
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

fn installed_languages(list: &str, wanted: &[&Model]) -> Vec<&'static str> {
    let installed = |lang: &str| list.lines().any(|entry| entry.trim() == lang);
    let mut languages: Vec<_> = wanted
        .iter()
        .map(|m| m.tag)
        .filter(|tag| installed(tag))
        .collect();
    // Preserve the bilingual English/Chinese behaviour if a local installation
    // already includes both, without requiring Chinese for every English user.
    if wanted.len() == 1 && installed("chi_sim") {
        languages.push("chi_sim");
    }
    languages
}

fn native(
    executable: &Path,
    gray: &GrayImage,
    languages: &str,
    psm: &str,
    data: Option<&Path>,
) -> Result<Lines> {
    let mut cmd = tool_command(executable);
    cmd.args(["stdin", "stdout"]);
    if let Some(dir) = data {
        cmd.arg("--tessdata-dir").arg(dir);
    }
    // Set the output parameter directly. A directory of standalone traineddata
    // files has no configs/tsv file, so a positional "tsv" argument can silently
    // produce plain text, losing the locations needed by the translation layer.
    cmd.args(["-l", languages, "--psm", psm, "-c", "tessedit_create_tsv=1"]);
    process(cmd, gray, true)
}

// Each asset lives under its own digest. The CLI accepts only one
// --tessdata-dir, so present the verified files together for the lifetime
// of one command. No model or config is installed in a system directory.
fn local_models(paths: &[PathBuf], wanted: &[&Model]) -> Result<tempfile::TempDir> {
    let dir = paths
        .first()
        .and_then(|path| path.parent())
        .context("无法读取 Tesseract 语言包")?;
    let data = tempfile::Builder::new()
        .prefix("tessdata-")
        .tempdir_in(dir)?;
    for (source, model) in paths.iter().zip(wanted) {
        let target = data.path().join(model.name);
        if std::fs::hard_link(source, &target).is_err() {
            std::fs::copy(source, &target)?;
        }
    }
    Ok(data)
}

fn portable(
    gray: &GrayImage,
    languages: &str,
    psm: &str,
    paths: &[PathBuf],
    allow_download: bool,
) -> Result<Lines> {
    // tesseract.js-core 6.1.2, Apache-2.0. The single file includes the entire
    // WebAssembly engine, verified byte-for-byte against the npm distribution.
    let core = Asset::raw(
        "tesseract-core-simd-lstm-6.1.2.cjs",
        "https://cdn.jsdelivr.net/npm/tesseract.js-core@6.1.2/tesseract-core-simd-lstm.wasm.js",
        3_954_569,
        "9d7c43fb206dc9f48475228b46bf35f888fa9e6259da2e67d5a75c77049f2dc7",
        false,
    );
    let ((mut cmd, _node_file), (path, _core_file)) = resolve(allow_download, |fetch| {
        Ok((node(fetch, None)?, core.obtain_locked(fetch, None)?))
    })?;
    ensure!(path.is_absolute(), "无效的 OCR 引擎路径");
    cmd.args(["-e", include_str!("tesseract/read.cjs"), "--"])
        .arg(path)
        .arg(gray.width().to_string())
        .arg(gray.height().to_string())
        .arg(psm)
        .arg(languages)
        .args(paths);
    process(cmd, gray, false)
}

fn process(mut cmd: Command, gray: &GrayImage, pgm: bool) -> Result<Lines> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("Tesseract 文字识别失败")?;
    let sent = (|| -> std::io::Result<()> {
        let mut writer = child.stdin.take().expect("piped OCR input");
        if pgm {
            write!(writer, "P5\n{} {}\n255\n", gray.width(), gray.height())?;
        }
        writer.write_all(gray.as_raw())
    })();
    let out = child.wait_with_output()?;
    ensure!(out.status.success(), "Tesseract 文字识别失败");
    sent?;
    let tsv = std::str::from_utf8(&out.stdout)?;
    if pgm {
        ensure!(
            tsv.starts_with("level\tpage_num\t"),
            "无法读取 Tesseract 文字位置"
        );
    }
    Ok(parse_tsv(tsv))
}

fn segmentation(width: u32, height: u32) -> &'static str {
    // Full-page layout analysis can discard a single short UI label as
    // noise. Orientation detection may already have doubled its dimensions.
    if height <= 128 || width > height.saturating_mul(3) {
        "6"
    } else {
        "3"
    }
}

// Keep discovery local to this crop. Orientation retries reuse its language
// list, while the next screenshot can pick up a newly installed engine.
pub(crate) fn reader(allow_download: bool, locale: &str) -> impl Fn(&GrayImage) -> Result<Lines> {
    let discovery = std::cell::OnceCell::new();
    move |gray: &GrayImage| {
        ensure!(!gray.is_empty(), "请先选择文字区域");
        let (wanted, executable, available) = discovery.get_or_init(|| {
            let wanted = models::for_locale(locale);
            let executable = installed("tesseract");
            let available = executable
                .as_deref()
                .map(|exe| installed_languages(&language_list(exe), &wanted))
                .unwrap_or_default();
            (wanted, executable, available)
        });
        recognize(
            gray,
            allow_download,
            wanted,
            executable.as_deref(),
            available,
        )
    }
}

fn recognize(
    gray: &GrayImage,
    allow_download: bool,
    wanted: &[&Model],
    executable: Option<&Path>,
    available: &[&str],
) -> Result<Lines> {
    let psm = segmentation(gray.width(), gray.height());
    let complete = languages_complete(wanted, available);
    if complete
        && let Some(exe) = executable
        && let Ok(lines) = native(exe, gray, &available.join("+"), psm, None)
    {
        return Ok(lines);
    }

    let paths = resolve(allow_download, |fetch| {
        wanted
            .iter()
            .map(|m| m.obtain(fetch))
            .collect::<Result<Vec<_>>>()
    });
    let paths = match (paths, executable) {
        (Ok(paths), _) => paths,
        (Err(_), Some(exe)) if !complete && !available.is_empty() => {
            // Offline users can still recognize languages that were installed
            // by the OS, even when another requested language is unavailable.
            return native(exe, gray, &available.join("+"), psm, None);
        }
        (Err(e), _) => return Err(e),
    };
    let languages = wanted.iter().map(|m| m.tag).collect::<Vec<_>>().join("+");
    if let Some(exe) = executable
        && let Ok(dir) = local_models(&paths, wanted)
        && let Ok(lines) = native(exe, gray, &languages, psm, Some(dir.path()))
    {
        return Ok(lines);
    }
    portable(gray, &languages, psm, &paths, allow_download)
}

fn languages_complete(wanted: &[&Model], available: &[&str]) -> bool {
    wanted.iter().all(|model| available.contains(&model.tag))
}

fn parse_tsv(text: &str) -> Vec<(String, [f32; 4])> {
    let mut lines: Vec<(String, [f32; 4])> = Vec::new();
    let mut last = None;
    for row in text.lines() {
        let fields: Vec<_> = row.splitn(12, '\t').collect();
        if fields.len() != 12 || fields[0] != "5" || fields[11].trim().is_empty() {
            continue;
        }
        let key = [fields[1], fields[2], fields[3], fields[4]];
        let [Ok(l), Ok(t), Ok(w), Ok(h)] =
            [fields[6], fields[7], fields[8], fields[9]].map(str::parse::<u32>)
        else {
            continue;
        };
        let [l, t, r, b] = [l, t, l.saturating_add(w), t.saturating_add(h)].map(|v| v as f32);
        if last == Some(key)
            && let Some((line, bounds)) = lines.last_mut()
        {
            let word = fields[11].trim();
            if !word.starts_with([
                ',', '.', ':', ';', '!', '?', ')', ']', '，', '。', '！', '？', '、', '）',
            ]) && !line.ends_with(['(', '[', '（', '，', '。', '！', '？', '、'])
            {
                line.push(' ');
            }
            line.push_str(word);
            let [a, c, x, y] = *bounds;
            *bounds = [a.min(l), c.min(t), x.max(r), y.max(b)];
        } else {
            lines.push((fields[11].trim().into(), [l, t, r, b]));
            last = Some(key);
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    #[test]
    fn native_model_directory_lasts_for_one_recognition() -> anyhow::Result<()> {
        let root = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        let sources = vec![root.path().join("a"), root.path().join("b")];
        std::fs::write(&sources[0], b"ja")?;
        std::fs::write(&sources[1], b"en")?;
        let files = super::local_models(&sources, &super::models::for_locale("ja"))?;
        let path = files.path().to_owned();
        assert_eq!(std::fs::read(path.join("jpn.traineddata"))?, b"ja");
        assert_eq!(std::fs::read(path.join("eng.traineddata"))?, b"en");
        drop(files);
        assert!(!path.exists());
        assert!(sources.iter().all(|p| p.is_file()));
        Ok(())
    }

    #[test]
    fn background_reads_never_request_downloads() {
        let missing: anyhow::Result<()> = super::resolve(false, |fetch| {
            assert!(!fetch);
            anyhow::bail!("missing")
        });
        assert!(missing.is_err());
        let cached = super::resolve(true, |fetch| {
            assert!(!fetch);
            Ok(7)
        })
        .unwrap();
        assert_eq!(cached, 7);
    }

    #[test]
    fn native_languages_preserve_locale_and_skip_untrusted_entries() {
        let list = "List of available languages (4):\nfoo+bar\nchi_sim\neng\njpn\n";
        let wanted = super::models::for_locale("ja");
        assert_eq!(super::installed_languages(list, &wanted), ["jpn", "eng"]);
        assert_eq!(
            super::installed_languages(list, &super::models::for_locale("en")),
            ["eng", "chi_sim"]
        );
        assert!(super::installed_languages("foo+bar\nosd", &wanted).is_empty());
        assert_eq!(
            super::installed_languages("eng\nukr\nchi_sim", &super::models::for_locale("uk")),
            ["ukr", "eng"]
        );
    }

    #[test]
    fn english_alone_cannot_satisfy_a_requested_source_language() {
        for (locale, tag) in [
            ("uk", "ukr"),
            ("ms", "msa"),
            ("fa", "fas"),
            ("cs", "ces"),
            ("sv", "swe"),
            ("da", "dan"),
            ("fi", "fin"),
            ("no", "nor"),
            ("el", "ell"),
            ("he", "heb"),
            ("hu", "hun"),
            ("ro", "ron"),
        ] {
            let wanted = super::models::for_locale(locale);
            assert!(!super::languages_complete(&wanted, &["eng"]));
            assert!(!super::languages_complete(&wanted, &[tag]));
            assert!(super::languages_complete(&wanted, &[tag, "eng"]));
        }
    }

    #[test]
    fn short_labels_use_block_segmentation_and_keep_attached_punctuation() {
        assert_eq!(super::segmentation(88, 52), "6");
        assert_eq!(super::segmentation(1200, 900), "3");
        let rows = "5\t1\t1\t1\t1\t1\t7\t5\t16\t12\t99\tHi\n5\t1\t1\t1\t1\t2\t24\t5\t2\t12\t98\t!";
        assert_eq!(
            super::parse_tsv(rows),
            vec![("Hi!".to_owned(), [7., 5., 26., 17.])]
        );
    }

    #[test]
    fn tsv_words_group_only_within_their_line() {
        let words = "5\t1\t1\t1\t1\t1\t11\t5\t8\t16\t99\thello\n5\t1\t1\t1\t1\t2\t21\t3\t15\t15\t98\tworld\n5\t1\t1\t2\t1\t1\t10\t30\t10\t15\t87\tsecond";
        assert_eq!(
            super::parse_tsv(words),
            vec![
                ("hello world".to_owned(), [11., 3., 36., 21.]),
                ("second".to_owned(), [10., 30., 20., 45.])
            ]
        );
    }
}
