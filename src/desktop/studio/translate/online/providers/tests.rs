use super::*;

#[test]
fn azure_tone_requires_a_named_deployment() {
    for name in ["westus", "westus|", "westus|general", "westus|a|b"] {
        assert!(Provider::configured(7, "key".into(), name.into()).is_none());
    }
    assert!(Provider::configured(4, "key".into(), String::new()).is_some());
    assert!(Provider::configured(4, "bad\nkey".into(), "westus".into()).is_none());
    for (id, style) in [(7, "informal"), (8, "formal")] {
        let Some(Provider::Azure { region, tone, .. }) =
            Provider::configured(id, "key".into(), "westus|demo-model".into())
        else {
            panic!()
        };
        assert_eq!(region, "westus");
        let body = azure_input("zh", "no", "第一行\n第二行", tone.as_ref());
        assert_eq!(body["inputs"][1]["text"], "第二行");
        assert_eq!(body["inputs"][0]["language"], "zh-Hans");
        let target = &body["inputs"][1]["targets"][0];
        assert_eq!(target["tone"], style);
        assert_eq!(target["language"], "nb");
        assert_eq!(target["deploymentName"], "demo-model");
        assert_eq!(target["allowFallback"], false);
    }
}

#[test]
fn provider_payloads_keep_input_order_and_language_direction() {
    let body = google_input("zh_hant", "en", "第一行\n第二行");
    assert_eq!(body["source"], "zh-TW");
    assert_eq!(body["q"], json!(["第一行", "第二行"]));
    assert_eq!(body["format"], "text");
    let body = index_input("ja", "zh_hant", "a\nb");
    let prompt = body["messages"][0]["content"].as_str().unwrap();
    assert!(prompt.contains("日语") && prompt.contains("繁体中文") && prompt.ends_with("a\nb"));
    assert_eq!(body["chat_template_kwargs"]["enable_thinking"], false);
    for language in super::super::LANGUAGES.iter() {
        assert_ne!(language_name(&language.code), language.code.as_str());
    }
}

#[test]
fn extracts_provider_specific_rows_and_rejects_bad_payloads() {
    let google = Provider::Google(String::new());
    let azure = Provider::Azure {
        key: String::new(),
        region: String::new(),
        tone: None,
    };
    let youdao = Provider::Youdao(String::new(), String::new());
    let baidu = Provider::Baidu(String::new(), String::new());
    let samples = [
        (
            &google,
            json!({"data":{"translations":[{"translatedText":"a"},{"translatedText":"b"}]}}),
        ),
        (
            &azure,
            json!({"value":[{"translations":[{"text":"a"}]},{"translations":[{"text":"b"}]}]}),
        ),
        (&youdao, json!({"errorCode":"0","translation":["a","b"]})),
        (&baidu, json!({"trans_result":[{"dst":"a"},{"dst":"b"}]})),
        (
            &Provider::Index,
            json!({"choices":[{"message":{"content":"<think>…</think>\na\nb"}}]}),
        ),
    ];
    for (provider, response) in samples {
        assert_eq!(provider.extract(&response).unwrap(), "a\nb");
        assert!(provider.extract(&json!({})).is_err());
    }
    assert!(
        Provider::Index
            .extract(&json!({"choices":[{"finish_reason":"length","message":{"content":"ab"}}]}))
            .is_err()
    );
    assert!(
        youdao
            .extract(&json!({"errorCode":"110","translation":["bad"]}))
            .is_err()
    );
}
