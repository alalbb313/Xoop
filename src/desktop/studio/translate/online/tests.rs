use super::*;
use serde_json::json;

#[test]
fn recent_words_share_case_but_not_accounts() {
    let fetch = || {
        Ok(Dictionary {
            word: "Road".into(),
            meanings: vec!["道路".into()],
            ..Default::default()
        })
    };
    dictionary::cached("first", "Road", fetch).unwrap();
    let entry = dictionary::cached("first", "road", || panic!("duplicate lookup")).unwrap();
    assert_eq!(entry.word, "road");
    assert_eq!(entry.meanings, ["道路"]);
    assert!(dictionary::cached("other", "road", || anyhow::bail!("not found")).is_err());
}

#[test]
fn merged_rows_retry_individually_and_missing_rows_keep_their_own_box() {
    let source = "  Open  \r\n\nread\nClose\n";
    let out = batches(source, 500, true, &AtomicBool::new(false), |query| {
        Ok(match query {
            "Open\nread\nClose" => "打开并关闭",
            "Open" => "打开",
            "read" => "read",
            "Close" => "关闭\n窗口",
            _ => panic!("unexpected batch"),
        }
        .into())
    })
    .unwrap();
    assert_eq!(out.text, "  打开  \r\n\nread\n关闭 窗口\n");
    assert!(out.partial);
}

#[test]
fn unicode_boundaries_and_whitespace_survive_chunking() {
    let input = " 一二三。   😀abcdefg   \n \n末行 \n";
    let out = batches(input, 5, false, &AtomicBool::new(false), |query| {
        assert!(query.chars().count() <= 5);
        Ok(query.to_uppercase())
    })
    .unwrap();
    assert_eq!(out.text, input.to_uppercase());
    assert!(!out.partial);
}

#[test]
fn twenty_rows_per_batch_and_cancellation_before_retry() {
    let input = vec!["word"; 21].join("\n");
    let mut sizes = Vec::new();
    let stop = AtomicBool::new(false);
    let out = batches(&input, 500, false, &stop, |query| {
        sizes.push(query.lines().count());
        Ok(query.to_owned())
    })
    .unwrap();
    assert_eq!(out.text, input);
    assert_eq!(sizes, vec![20, 1]);
    let cancelled = batches(&input, 500, false, &stop, |_| {
        assert!(!stop.swap(true, Ordering::Relaxed));
        Ok("merged".into())
    });
    assert!(cancelled.is_err());
}

#[test]
fn transport_failure_does_not_repeat_each_row_or_report_success() {
    let mut calls = 0;
    let out = batches("first\nsecond", 500, false, &AtomicBool::new(false), |_| {
        calls += 1;
        anyhow::bail!("unavailable")
    });
    assert!(out.is_err());
    assert_eq!(calls, 1);
}

#[test]
fn official_dictionary_and_translation_only_gloss() {
    let full = json!({
        "errorCode":"0",
        "result":[{"ec":{
            "basic":{
                "ukPhonetic":"rəʊd","usPhonetic":"roʊd",
                "explains":[{"text":"n.","explain":["道路"]}],
                "wordFormats":[{"name":"复数","value":"roads"}],
                "exam_type":["CET4"]
            },
            "web":[{"phrase":"main road","meaning":"主路"}],
            "sentenceSample":[{"sentence":"Turn onto the road.","translation":"转上这条路。"}]
        }}]
    });
    let entry = dictionary::parse("road", &full).unwrap();
    assert_eq!(entry.meanings, ["n. 道路"]);
    assert_eq!(entry.forms, ["复数 roads"]);
    assert_eq!(entry.tags, ["CET4"]);
    assert_eq!(entry.uk, "rəʊd");
    assert_eq!(entry.us, "roʊd");
    assert_eq!(entry.examples.len(), 2);
    let simple = dictionary::parse("road", &json!({"errorCode":0,"translation":["道路"]})).unwrap();
    assert_eq!(simple.meanings, ["道路"]);
    assert!(dictionary::parse("road", &json!({"errorCode":110})).is_none());
}
