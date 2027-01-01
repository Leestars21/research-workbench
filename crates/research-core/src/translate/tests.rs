use super::*;
use crate::test_support::{core, serve, FakeService};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};

#[test]
fn translation_cache_follows_service_configuration_and_parameter_overrides(){
    let (_temp,core)=core();
    let service=serve(|_|(200,json!({"choices":[{"message":{"content":"合成译文"}}]}).to_string()));
    let configuration=json!({"id":"translation-model","type":"openai-compatible","name":"合成翻译模型","baseUrl":service.url,"defaultModel":"model-a","capabilities":["translate"]});
    core.call("providers.save",configuration.clone()).unwrap();core.call("providers.secret.set",json!({"id":"translation-model","value":"synthetic-key"})).unwrap();
    let request=json!({"text":"A synthetic paragraph.","provider":"translation-model"});
    let first=core.call("translate.run",request.clone()).unwrap();assert_eq!(first["cached"],false);assert!(first["generation"]["confirmed"]["model"].is_null());
    assert_eq!(first["generation"]["sent"]["model"],"model-a");assert_eq!(first["generation"]["sent"]["temperature"].as_f64(),Some(0.0));
    assert!(first["generation"]["requested"].get("temperature").is_none());
    assert_eq!(core.call("translate.run",request.clone()).unwrap()["cached"],true);
    let mut changed=configuration;changed["baseUrl"]=json!(format!("{}/other",service.url));core.call("providers.save",changed).unwrap();
    assert_eq!(core.call("translate.run",request.clone()).unwrap()["cached"],false);
    core.put_setting("functionGenerationOverrides",&json!({"translate":{"model":"model-b","temperature":0.2,"timeoutSeconds":15}})).unwrap();
    let overridden=core.call("translate.run",request).unwrap();assert_eq!(overridden["cached"],false);assert_eq!(overridden["generation"]["sent"]["model"],"model-b");
    assert_eq!(overridden["generation"]["sent"]["temperature"],0.2);assert_eq!(overridden["generation"]["sent"]["timeoutSeconds"],15);
    assert_eq!(service.seen.lock().unwrap().len(),3);
}

#[test]
fn unverified_translation_source_never_reaches_a_service(){
    let (_temp,core)=core();
    let service=serve(|_|(200,json!({"responseStatus":200,"responseData":{"translatedText":"合成译文"}}).to_string()));
    core.call("providers.save",json!({"id":"mymemory","baseUrl":service.url})).unwrap();
    let request=json!({"text":"A synthetic paragraph.","sourceSnapshot":{"paperId":"synthetic-paper","attachmentKey":"SYNTH001","contentStatus":"unverified","contentSha256":""}});
    assert!(core.call("translate.run",request).unwrap_err().contains("尚未核验"));assert!(service.seen.lock().unwrap().is_empty());
}

#[test]
fn translation_can_use_service_defaults_after_shared_reasoning_is_cleared(){
    let (_temp,core)=core();
    let service=serve(|_|(200,json!({"responseStatus":200,"responseData":{"translatedText":"合成译文"}}).to_string()));
    core.call("providers.save",json!({"id":"mymemory","baseUrl":service.url})).unwrap();
    core.put_setting("generationDefaults",&json!({"model":"agent-model","reasoningEffort":"high"})).unwrap();
    let request=json!({"text":"A synthetic paragraph.","failureDetail":true});
    assert_eq!(core.call("translate.run",request.clone()).unwrap()["category"],"unsupported");
    core.put_setting("functionGenerationOverrides",&json!({"translate":{"reasoningEffort":Value::Null}})).unwrap();
    assert_eq!(core.call("translate.run",request).unwrap()["status"],"completed");
    assert_eq!(service.seen.lock().unwrap().len(),1);
}

#[test]
fn formulas_survive_translation_untouched() {
    let (protected, kept) = protect_math("The posterior 𝑝(𝐲|𝐱) = 𝒩(𝑓1, 𝑓2) is Gaussian, with $\\sigma_y = 250$ MPa and α ≤ 0.05.");
    assert_eq!(kept.len(), 3, "{protected} {kept:?}");
    assert!(kept.contains(&"$\\sigma_y = 250$".to_string()));
    assert!(kept[0].starts_with("𝑝(𝐲|𝐱) = 𝒩(𝑓1, 𝑓2)"));
    assert!(protected.contains("QZX0QZ") && !protected.contains('𝑝') && !protected.contains('$'));
    let (restored, lost) = restore_math("后验 qzx0qz 是高斯分布，其中 QZX1QZ MPa 且 QZX2QZ。", &kept);
    assert_eq!(lost, 0);
    assert!(restored.contains("𝑝(𝐲|𝐱) = 𝒩(𝑓1, 𝑓2)") && restored.contains("$\\sigma_y = 250$") && restored.contains("α ≤ 0.05"));
    assert_eq!(restore_math("没有保留任何标记", &kept).1, 3);
    // Prices and plain numbers are not formulas.
    assert!(protect_math("It costs $5 and takes 3 days.").1.is_empty());
}
#[test]
fn language_detection_and_single_words() {
    assert_eq!(detect_language("Bayesian calibration of composites"), "en");
    assert_eq!(detect_language("复合材料的贝叶斯标定 (Bayesian)"), "zh");
    assert_eq!(detect_language("12.5 ± 0.3"), "unknown");
    assert!(single_word("heteroscedastic") && single_word("ply-level") && !single_word("two words") && !single_word("x"));
    assert_eq!(youdao_input("short"), "short");
    assert_eq!(youdao_input("abcdefghijklmnopqrstuvwxyz"), "abcdefghij26qrstuvwxyz");
    let pieces = split_for_bytes(&"A sentence of moderate length. ".repeat(40), 120);
    assert!(pieces.len() > 5 && pieces.iter().all(|p| p.len() <= 120));
}
#[test]
fn translation_uses_cache_fallback_and_reports_failures_plainly() {
    let (_temp, core) = core();
    let quota = Arc::new(Mutex::new(false));
    let exhausted = quota.clone();
    let memory = serve(move |request| {
        if *exhausted.lock().unwrap() {
            return (200, json!({"responseStatus":429,"responseData":{"translatedText":"MYMEMORY WARNING: YOU USED ALL AVAILABLE FREE TRANSLATIONS"},"responseDetails":"quota"}).to_string());
        }
        assert!(request.contains("langpair=en%7Czh-CN"), "{request}");
        (200, json!({"responseStatus":200,"responseData":{"translatedText":"贝叶斯推断 QZX0QZ 量化不确定性。"}}).to_string())
    });
    let deepl = serve(|request| {
        if !request.contains("DeepL-Auth-Key deepl-secret-value") {
            return (403, "{}".into());
        }
        assert!(request.contains("\"target_lang\":\"ZH-HANS\""));
        (200, json!({"translations":[{"text":"来自 DeepL 的译文 QZX0QZ"}]}).to_string())
    });
    core.call("providers.save", json!({"id":"mymemory","baseUrl":memory.url})).unwrap();
    core.call("providers.save", json!({"id":"deepl","baseUrl":deepl.url})).unwrap();
    let sentence = "Bayesian inference with $\\theta$ quantifies uncertainty.";
    let first = core.call("translate.run", json!({"text":sentence})).unwrap();
    assert_eq!(first["translated"], "贝叶斯推断 $\\theta$ 量化不确定性。");
    assert_eq!(first["source"], "en");
    assert_eq!(first["target"], "zh");
    assert_eq!(first["cached"], false);
    assert_eq!(first["formulasProtected"], 1);
    assert_eq!(first["provider"]["id"], "mymemory");
    let requests = memory.seen.lock().unwrap().len();
    let again = core.call("translate.run", json!({"text":sentence})).unwrap();
    assert_eq!(again["cached"], true);
    assert_eq!(memory.seen.lock().unwrap().len(), requests, "a cached translation makes no request");
    assert_eq!(core.call("translate.run", json!({"text":sentence,"force":true})).unwrap()["cached"], false);
    // Quota exhausted: the service's warning text is not passed off as a translation.
    *quota.lock().unwrap() = true;
    let failed = core.call("translate.run", json!({"text":"A different sentence."})).unwrap_err();
    assert!(failed.contains("额度已用尽") && !failed.contains("MYMEMORY WARNING"), "{failed}");
    // A key-less DeepL is reported as missing credentials, and never contacted.
    let no_key = core.call("translate.run", json!({"text":"A different sentence.","provider":"deepl"})).unwrap_err();
    assert!(no_key.contains("尚未填写密钥"));
    assert!(deepl.seen.lock().unwrap().is_empty());
    core.call("providers.secret.set", json!({"id":"deepl","value":"deepl-secret-value"})).unwrap();
    let fallback = core.call("translate.run", json!({"text":"Another sentence with $x$.","fallback":"deepl"})).unwrap();
    assert_eq!(fallback["fallbackUsed"], true);
    assert_eq!(fallback["provider"]["id"], "deepl");
    assert_eq!(fallback["translated"], "来自 DeepL 的译文 $x$");
    assert_eq!(fallback["warnings"][0]["category"], "quota");
    // Wrong key: classified, and the key never appears in what the user sees.
    core.call("providers.secret.set", json!({"id":"deepl","value":"wrong-key-12345"})).unwrap();
    let rejected = core.call("providers.test", json!({"id":"deepl"})).unwrap();
    assert_eq!(rejected["status"], "failed");
    assert_eq!(rejected["category"], "auth");
    assert!(!rejected.to_string().contains("wrong-key-12345"));
    assert_eq!(core.call("translate.history", json!({})).unwrap()["total"], 2);
    assert_eq!(core.call("translate.history", json!({"clear":true})).unwrap()["cleared"], 2);
    assert!(core.call("translate.run", json!({"text":"   "})).is_err());
    assert!(core.call("translate.run", json!({"text":"12.5 ± 0.3"})).unwrap_err().contains("无法识别源语言"));
}
#[test]
fn single_words_get_a_dictionary_entry_and_chinese_goes_to_english() {
    let (_temp, core) = core();
    let dictionary = serve(|request| {
        if request.contains("/entries/en/heteroscedastic") {
            (200, json!([{"word":"heteroscedastic","phonetic":"/ˌhɛtəɹəʊskɪˈdæstɪk/","meanings":[{"partOfSpeech":"adjective","definitions":[{"definition":"Having unequal variances.","example":"a heteroscedastic model"}]}],"license":{"name":"CC BY-SA 3.0","url":"https://creativecommons.org/licenses/by-sa/3.0"},"sourceUrls":["https://en.wiktionary.org/wiki/heteroscedastic"]}]).to_string())
        } else {
            (404, json!({"title":"No Definitions Found"}).to_string())
        }
    });
    let memory = serve(|request| {
        let translated = if request.contains("langpair=zh-CN%7Cen") { "Bayesian calibration" } else { "异方差的" };
        (200, json!({"responseStatus":200,"responseData":{"translatedText":translated}}).to_string())
    });
    core.call("providers.save", json!({"id":"free-dictionary","baseUrl":dictionary.url})).unwrap();
    core.call("providers.save", json!({"id":"mymemory","baseUrl":memory.url})).unwrap();
    let word = core.call("translate.run", json!({"text":"heteroscedastic"})).unwrap();
    assert_eq!(word["translated"], "异方差的");
    assert_eq!(word["dictionary"]["found"], true);
    assert_eq!(word["dictionary"]["meanings"][0]["definitions"][0]["definition"], "Having unequal variances.");
    assert_eq!(word["dictionary"]["attribution"]["license"], "CC BY-SA 3.0");
    let unknown = core.call("translate.run", json!({"text":"qwertyzz"})).unwrap();
    assert_eq!(unknown["dictionary"]["found"], false);
    let sentence = core.call("translate.run", json!({"text":"two words"})).unwrap();
    assert!(sentence["dictionary"].is_null());
    let chinese = core.call("translate.run", json!({"text":"贝叶斯标定"})).unwrap();
    assert_eq!(chinese["source"], "zh");
    assert_eq!(chinese["target"], "en");
    assert_eq!(chinese["translated"], "Bayesian calibration");
    assert_eq!(core.call("providers.test", json!({"id":"free-dictionary"})).unwrap()["status"], "failed");
}

/// A fake MyMemory that answers every request with `reply`.
fn memory(reply: &'static str) -> FakeService {
    serve(move |_| (200, json!({"responseStatus":200,"responseData":{"translatedText":reply}}).to_string()))
}
/// A fake MyMemory whose first request waits until the test releases it. The receiver
/// reports that the first request has arrived.
fn gated_memory(reply: &'static str) -> (FakeService, mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (arrived, arrival) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let first = AtomicBool::new(true);
    let service = serve(move |_| {
        if first.swap(false, Ordering::SeqCst) {
            let _ = arrived.send(());
            let _ = released.recv_timeout(Duration::from_secs(10));
        }
        (200, json!({"responseStatus":200,"responseData":{"translatedText":reply}}).to_string())
    });
    (service, arrival, release)
}
fn requests(service: &FakeService) -> usize {
    service.seen.lock().unwrap().len()
}

#[test]
fn pdf_line_breaks_are_rebuilt_into_paragraphs() {
    // Layout line ends inside a paragraph are spaces; a hyphenated syllable break is rejoined.
    assert_eq!(paragraphs("studies that attempt to incorporate failure con-\nstraints into the optimisation\r\ndesign of composite wings"), vec!["studies that attempt to incorporate failure constraints into the optimisation design of composite wings"]);
    // Hyphens that belong to the word stay.
    assert_eq!(paragraphs("the Navier-\nStokes equations and a state-of-the-\nart COVID-\n19 model"), vec!["the Navier-Stokes equations and a state-of-the-art COVID-19 model"]);
    assert_eq!(paragraphs("x -\ny"), vec!["x - y"]);
    // No space is invented between Chinese characters; one is kept towards Latin text.
    assert_eq!(paragraphs("复合材料的贝叶\n斯标定，\n以及 Bayesian\n方法"), vec!["复合材料的贝叶斯标定，以及 Bayesian 方法"]);
    // A blank line separates paragraphs; soft hyphens and stray spaces disappear.
    assert_eq!(paragraphs("  First para\u{ad}graph,\nline two.\n\n \nSecond   paragraph. \n"), vec!["First paragraph, line two.", "Second paragraph."]);
    assert!(paragraphs(" \n\n ").is_empty());
}
#[test]
fn a_hyphen_that_is_not_a_syllable_break_is_kept() {
    // No typesetter leaves one letter or a digit before a syllable break, and an acronym
    // is not broken at all: these hyphens are written.
    assert_eq!(paragraphs("the p-\nvalue of a 3-\ndimensional x-\nray scan"), vec!["the p-value of a 3-dimensional x-ray scan"]);
    assert_eq!(paragraphs("(a-\nb) with DNA-\nbinding and pH-\nsensitive CO2-\nrich gels"), vec!["(a-b) with DNA-binding and pH-sensitive CO2-rich gels"]);
    // Syllable breaks are still joined, also in a capitalised word and after a bracket.
    assert_eq!(paragraphs("Optimi-\nsation of (con-\nstraints) in lam-\ninates"), vec!["Optimisation of (constraints) in laminates"]);
}
#[test]
fn long_text_is_only_cut_between_sentences() {
    // Every full stop here is inside a number, an abbreviation or a name, except the last.
    let sentence = "The coefficient of variation was 0.085 for the unnotched specimens (Fig. 7), which Smith et al. and J. Doe attribute to voids, i.e. to porosity above approx. 2.5 %, see Eq. (3) vs. Ref. 12.";
    let paragraph = [sentence; 5].join(" ");
    let pieces = split_for_bytes(&paragraph, MYMEMORY_QUERY_BYTES);
    assert!(pieces.len() > 1 && pieces.iter().all(|piece| piece.len() <= MYMEMORY_QUERY_BYTES), "{pieces:?}");
    // Cut at spaces only, and only after a whole sentence.
    assert_eq!(pieces.join(" "), paragraph);
    assert!(pieces.iter().all(|piece| piece.starts_with("The coefficient") && piece.ends_with("Ref. 12.")), "{pieces:?}");
    // A sentence end is a mark followed by a space; the mark alone is not one.
    assert_eq!(split_for_bytes("Is a != b? Yes; in .NET 4.5 it is. (It was not.) See v1.2!", 20), vec!["Is a != b? Yes;", "in .NET 4.5 it is.", "(It was not.)", "See v1.2!"]);
    // Chinese sentences end at their own marks, with nothing after them.
    let chinese = "预测强度的变异系数为 0.085，开孔试样为 0.112。".repeat(12);
    let pieces = split_for_bytes(&chinese, MYMEMORY_QUERY_BYTES);
    assert!(pieces.len() > 1 && pieces.iter().all(|piece| piece.len() <= MYMEMORY_QUERY_BYTES && piece.ends_with("0.112。")), "{pieces:?}");
    assert_eq!(pieces.concat(), chinese);
}
#[test]
fn a_long_paragraph_reaches_the_service_with_its_numbers_whole() {
    let (_temp, core) = core();
    let service = echo();
    core.call("providers.save", json!({"id":"mymemory","baseUrl":service.url})).unwrap();
    let sentence = "It was 0.085 for the unnotched specimens and 0.112 for the open-hole specimens shown in Fig. 7.";
    let paragraph = [sentence; 6].join(" ");
    let result = core.call("translate.run", json!({"text":paragraph})).unwrap();
    let sent: Vec<String> = service.seen.lock().unwrap().iter().map(|request| sent_text(request)).collect();
    assert!(sent.len() > 1, "{sent:?}");
    assert!(sent.iter().all(|piece| piece.ends_with("in Fig. 7.")), "{sent:?}");
    assert_eq!(sent.join(" "), paragraph);
    assert!(text(&result, "translated").matches("0.085").count() == 6 && !text(&result, "translated").contains("0. "), "{result}");
}
#[test]
fn restoring_tokens_leaves_the_rest_of_the_translation_alone() {
    // Nothing was protected: what the service wrote is what is returned.
    let plain = "The ratio is 3 : 1 and a != b , as in the .NET framework ; is it so ?";
    assert_eq!(restore_math(plain, &[]), (plain.to_string(), 0));
    // The space a token was sent with goes when a mark follows the token. Spaces elsewhere
    // and those inside the formula that is put back are not the token's.
    let kept = vec!["$f : X \\to Y$".to_string(), "α ≤ 0.05".to_string()];
    assert_eq!(restore_math("With QZX0QZ , where 3 : 1 holds and QZX1QZ .", &kept), ("With $f : X \\to Y$, where 3 : 1 holds and α ≤ 0.05.".to_string(), 0));
    assert_eq!(restore_math("映射 QZX0QZ ：比例 3 : 1 ，且 QZX1QZ 。", &kept).0, "映射 $f : X \\to Y$：比例 3 : 1 ，且 α ≤ 0.05。");
    // The same through a translation: a service's own spacing is not "corrected".
    let (_temp, core) = core();
    let service = memory("In the .NET framework the ratio a : b is not 3 : 1 !");
    core.call("providers.save", json!({"id":"mymemory","baseUrl":service.url})).unwrap();
    let result = core.call("translate.run", json!({"text":"在该框架中，比例不是三比一！"})).unwrap();
    assert_eq!(result["translated"], "In the .NET framework the ratio a : b is not 3 : 1 !");
}
#[test]
fn two_amounts_of_money_are_not_a_formula() {
    let amounts = "The price rose from $5 to $10 per unit, or $5–$10 in total.";
    assert_eq!(protect_math(amounts), (amounts.to_string(), vec![]));
    // A formula has no space inside its delimiters and no digit after the closing one.
    let (protected, kept) = protect_math("from $5 to $10, where $x$ and $\\sigma_y = 250$ MPa cost $ 3 and $ 4");
    assert_eq!(kept, vec!["$x$", "$\\sigma_y = 250$"]);
    assert_eq!(protected, "from $5 to $10, where QZX0QZ and QZX1QZ MPa cost $ 3 and $ 4");
    // Display formulas and the bracket forms are delimited unambiguously.
    assert_eq!(protect_math("so $$ a + b $$ and \\( c \\) hold").1, vec!["$$ a + b $$", "\\( c \\)"]);
}
#[test]
fn a_sentence_that_runs_over_a_page_break_stays_one_paragraph() {
    // A selection across two pages has a blank line at the page boundary.
    assert_eq!(paragraphs("There have been studies that attempt to\n\nincorporate failure constraints into the design."), vec!["There have been studies that attempt to incorporate failure constraints into the design."]);
    assert_eq!(paragraphs("the optimisation of failure con-\n\nstraints, weight,\n\nCost and stiffness"), vec!["the optimisation of failure constraints, weight, Cost and stiffness"]);
    assert_eq!(paragraphs("本文提出了一种\n\n新的标定方法。"), vec!["本文提出了一种新的标定方法。"]);
    // A finished sentence, a heading or a new sentence in upper case starts a new paragraph.
    assert_eq!(paragraphs("The model is calibrated.\n\nthe second page starts in lower case"), vec!["The model is calibrated.", "the second page starts in lower case"]);
    assert_eq!(paragraphs("2 Methods\n\nThe model is calibrated"), vec!["2 Methods", "The model is calibrated"]);
    assert_eq!(paragraphs("标定结果如下：\n\n模型一"), vec!["标定结果如下：", "模型一"]);
    assert_eq!(paragraphs("方法如下。\n\n本文"), vec!["方法如下。", "本文"]);
}
#[test]
fn formula_tokens_are_restored_however_the_service_wrote_them() {
    let kept = vec!["α ≤ 0.05".to_string(), "$x$".to_string()];
    // Lower case, spaces inside the token, and a token used twice.
    let (restored, lost) = restore_math("当 qzx 0 qz 时取 Qzx1Qz，否则 QZX1QZ 。", &kept);
    assert_eq!(lost, 0);
    assert_eq!(restored, "当 α ≤ 0.05 时取 $x$，否则 $x$。");
    // A token the service invented is left alone and the missing one is counted.
    let (restored, lost) = restore_math("QZX0QZ and QZX7QZ", &kept);
    assert_eq!((restored.as_str(), lost), ("α ≤ 0.05 and QZX7QZ", 1));
    // Letter case changes that alter byte lengths elsewhere in the text are harmless.
    assert_eq!(restore_math("İstanbul QZX1QZ", &kept), ("İstanbul $x$".to_string(), 1));
}
#[test]
fn a_selection_is_translated_paragraph_by_paragraph() {
    let (_temp, core) = core();
    let service = memory("译文");
    core.call("providers.save", json!({"id":"mymemory","baseUrl":service.url})).unwrap();
    // One paragraph broken over three layout lines is one request without line breaks.
    let wrapped = core.call("translate.run", json!({"text":"Failure con-\nstraints are incorporated\ninto the design."})).unwrap();
    assert_eq!(wrapped["status"], "completed");
    assert_eq!(wrapped["text"], "Failure con-\nstraints are incorporated\ninto the design.");
    assert_eq!(wrapped["segments"], json!([{"text":"Failure constraints are incorporated into the design.","translated":"译文"}]));
    assert_eq!(requests(&service), 1);
    let sent = service.seen.lock().unwrap()[0].clone();
    assert!(sent.contains("q=Failure+constraints+are+incorporated+into+the+design.") && !sent.contains("%0A"), "{sent}");
    // The same passage with another line layout is the same cached translation.
    let reflowed = core.call("translate.run", json!({"text":"Failure constraints are\nincorporated into the design."})).unwrap();
    assert_eq!(reflowed["cached"], true);
    assert_eq!(requests(&service), 1);
    // Two paragraphs are two requests and stay two paragraphs. A paragraph that is only a
    // formula is not sent at all.
    let two = core.call("translate.run", json!({"text":"The first paragraph.\n\n𝑝(𝐲|𝐱) = 𝒩(𝑓1, 𝑓2)\n\nThe second paragraph."})).unwrap();
    assert_eq!(two["translated"], "译文\n\n𝑝(𝐲|𝐱) = 𝒩(𝑓1, 𝑓2)\n\n译文");
    assert_eq!(two["segments"].as_array().unwrap().len(), 3);
    assert_eq!(two["segments"][1], json!({"text":"𝑝(𝐲|𝐱) = 𝒩(𝑓1, 𝑓2)","translated":"𝑝(𝐲|𝐱) = 𝒩(𝑓1, 𝑓2)"}));
    assert_eq!(two["formulasProtected"], 1);
    assert_eq!(requests(&service), 3);
    // MyMemory's size limit counts the whole selection, not each paragraph.
    let long = format!("{}\n\n{}", "word ".repeat(600), "word ".repeat(600));
    assert!(core.call("translate.run", json!({"text":long})).unwrap_err().contains("单次最多翻译"));
    assert_eq!(requests(&service), 3);
}
#[test]
fn a_cancelled_translation_stops_between_requests_and_shows_nothing() {
    let (_temp, core) = core();
    let (service, arrival, release) = gated_memory("一段译文。");
    core.call("providers.save", json!({"id":"mymemory","baseUrl":service.url})).unwrap();
    // Cancelled before it starts: nothing is sent.
    core.call("request.cancel", json!({"requestId":"selection-0"})).unwrap();
    let never = core.call("translate.run", json!({"text":"A sentence.","requestId":"selection-0"})).unwrap();
    assert_eq!(never["status"], "cancelled");
    assert!(never["translated"].is_null());
    assert_eq!(requests(&service), 0);
    // Cancelled while the first of several requests is on the wire: the others are not sent.
    let long = "A sentence of moderate length about Bayesian calibration. ".repeat(30);
    let stopped = std::thread::scope(|scope| {
        let running = scope.spawn(|| core.call("translate.run", json!({"text":long,"requestId":"selection-1"})));
        arrival.recv_timeout(Duration::from_secs(10)).expect("the first request reaches the service");
        core.call("request.cancel", json!({"requestId":"selection-1"})).unwrap();
        release.send(()).unwrap();
        running.join().unwrap().unwrap()
    });
    assert_eq!(stopped["status"], "cancelled");
    assert!(stopped["translated"].is_null());
    assert_eq!(requests(&service), 1, "no further request after the cancellation");
    assert_eq!(core.call("translate.history", json!({})).unwrap()["total"], 0, "an unfinished translation is not kept");
    // The id is spent: the same id runs normally afterwards, in several requests.
    let done = core.call("translate.run", json!({"text":long,"requestId":"selection-1"})).unwrap();
    assert_eq!(done["status"], "completed");
    assert!(requests(&service) >= 4, "{}", requests(&service));
    // The pieces are put together as Chinese is written: without spaces between sentences.
    let pieces = requests(&service) - 1;
    assert_eq!(text(&done, "translated"), "一段译文。".repeat(pieces));
    // Cancelling one request leaves another one alone.
    core.call("request.cancel", json!({"requestId":"selection-2"})).unwrap();
    assert_eq!(core.call("translate.run", json!({"text":"Another sentence.","requestId":"selection-3"})).unwrap()["status"], "completed");
}
#[test]
fn an_answer_that_arrives_after_the_cancellation_is_kept_but_not_returned() {
    let (_temp, core) = core();
    let (service, arrival, release) = gated_memory("已经完成的译文。");
    core.call("providers.save", json!({"id":"mymemory","baseUrl":service.url})).unwrap();
    let outcome = std::thread::scope(|scope| {
        let running = scope.spawn(|| core.call("translate.run", json!({"text":"One short sentence.","requestId":"selection-9","failureDetail":true})));
        arrival.recv_timeout(Duration::from_secs(10)).expect("the request reaches the service");
        core.call("request.cancel", json!({"requestId":"selection-9"})).unwrap();
        release.send(()).unwrap();
        running.join().unwrap().unwrap()
    });
    assert_eq!(outcome["status"], "cancelled");
    assert!(outcome["translated"].is_null());
    // The quota was spent, so the same selection does not need the service again.
    let later = core.call("translate.run", json!({"text":"One short sentence."})).unwrap();
    assert_eq!(later["translated"], "已经完成的译文。");
    assert_eq!(later["cached"], true);
    assert_eq!(requests(&service), 1);
}
#[test]
fn failures_are_classified_data_when_the_caller_asks_for_them() {
    let (_temp, core) = core();
    let exhausted = serve(|_| (200, json!({"responseStatus":429,"responseData":{"translatedText":"MYMEMORY WARNING: YOU USED ALL AVAILABLE FREE TRANSLATIONS"}}).to_string()));
    let broken = serve(|_| (503, "{}".into()));
    core.call("providers.save", json!({"id":"mymemory","baseUrl":exhausted.url})).unwrap();
    core.call("providers.save", json!({"id":"deepl","baseUrl":broken.url})).unwrap();
    // Without the flag a failure stays an error text.
    assert!(core.call("translate.run", json!({"text":"A sentence."})).unwrap_err().starts_with("翻译：MyMemory 今日免费额度已用尽"));
    let quota = core.call("translate.run", json!({"text":"A sentence.","failureDetail":true})).unwrap();
    assert_eq!(quota["status"], "failed");
    assert_eq!(quota["category"], "quota");
    assert_eq!(quota["retryable"], true);
    assert_eq!(quota["provider"]["id"], "mymemory");
    assert!(!text(&quota["provider"], "name").is_empty(), "a failed service is always named");
    assert!(quota["translated"].is_null());
    assert!(text(&quota, "message").contains("额度已用尽") && !quota.to_string().contains("MYMEMORY WARNING"));
    // Missing credentials are an `auth` failure that a retry will not fix.
    let auth = core.call("translate.run", json!({"text":"A sentence.","provider":"deepl","failureDetail":true})).unwrap();
    assert_eq!((auth["category"].as_str(), auth["retryable"].as_bool()), (Some("auth"), Some(false)));
    // Primary and fallback both fail: the last failure is reported, the first is a warning.
    core.call("providers.secret.set", json!({"id":"deepl","value":"deepl-secret-value"})).unwrap();
    let both = core.call("translate.run", json!({"text":"A sentence.","fallback":"deepl","failureDetail":true})).unwrap();
    assert_eq!(both["status"], "failed");
    assert_eq!(both["category"], "service");
    assert_eq!(both["provider"]["id"], "deepl");
    assert_eq!(both["fallbackUsed"], true);
    assert_eq!(both["warnings"][0]["code"], "primary-failed");
    assert_eq!(both["warnings"][0]["category"], "quota");
    assert!(!both.to_string().contains("deepl-secret-value"));
    // A service that does not translate, and a service that does not exist.
    assert_eq!(core.call("translate.run", json!({"text":"A sentence.","provider":"free-dictionary","failureDetail":true})).unwrap()["category"], "unsupported");
    assert_eq!(core.call("translate.run", json!({"text":"A sentence.","provider":"missing","failureDetail":true})).unwrap()["category"], "config");
    // Text that cannot be translated at all says why.
    let unknown = core.call("translate.run", json!({"text":"12.5 ± 0.3","failureDetail":true})).unwrap();
    assert_eq!((unknown["status"].as_str(), unknown["code"].as_str(), unknown["category"].as_str()), (Some("failed"), Some("language-unknown"), Some("unsupported")));
    // With the language given, formulas and numbers alone are still nothing to translate:
    // no request is made and nothing is passed off as a translation.
    let sent = requests(&exhausted) + requests(&broken);
    let symbols = core.call("translate.run", json!({"text":"12.5 ± 0.3\n\n𝑝(𝐲|𝐱) = 𝒩(𝑓1, 𝑓2)","source":"en","failureDetail":true})).unwrap();
    assert_eq!((symbols["status"].as_str(), symbols["code"].as_str()), (Some("failed"), Some("nothing-to-translate")));
    assert!(core.call("translate.run", json!({"text":"\u{ad}","source":"en"})).unwrap_err().contains("没有需要翻译的文字"));
    assert_eq!(requests(&exhausted) + requests(&broken), sent);
    let long = core.call("translate.run", json!({"text":"word ".repeat(4100),"failureDetail":true})).unwrap();
    assert_eq!(long["code"], "text-too-long");
    assert!(text(&long, "message").contains("请分段翻译"));
    assert!(core.call("translate.run", json!({"text":" ","failureDetail":true})).is_err());
}
#[test]
fn the_cache_can_be_switched_off_and_is_limited() {
    let (_temp, core) = core();
    let service = memory("译文");
    core.call("providers.save", json!({"id":"mymemory","baseUrl":service.url})).unwrap();
    // Switched off: nothing is read and nothing is kept.
    core.call("settings.set", json!({"key":"translateCache","value":false})).unwrap();
    for _ in 0..2 {
        assert_eq!(core.call("translate.run", json!({"text":"The same sentence."})).unwrap()["cached"], false);
    }
    assert_eq!(requests(&service), 2);
    assert_eq!(core.call("translate.history", json!({})).unwrap()["total"], 0);
    // Switched on with the smallest limit: the oldest translations are dropped.
    core.call("settings.set", json!({"key":"translateCache","value":true})).unwrap();
    core.call("settings.set", json!({"key":"translateCacheLimit","value":1})).unwrap();
    for index in 0..53 {
        core.call("translate.run", json!({"text":format!("Sentence number {index}.")})).unwrap();
    }
    let history = core.call("translate.history", json!({"limit":200})).unwrap();
    assert_eq!(history["total"], 50);
    assert_eq!(history["items"].as_array().unwrap().len(), 50);
    assert_eq!(history["items"][0]["text"], "Sentence number 52.");
    assert_eq!(history["items"][49]["text"], "Sentence number 3.");
    assert_eq!(core.call("translate.run", json!({"text":"Sentence number 52."})).unwrap()["cached"], true);
    assert_eq!(core.call("translate.run", json!({"text":"Sentence number 0."})).unwrap()["cached"], false);
}
#[test]
fn dictionary_entries_are_cached_and_survive_a_failed_translation() {
    let (_temp, core) = core();
    let dictionary = serve(|request| {
        if request.contains("/entries/en/posterior") {
            (200, json!([{"word":"posterior","phonetics":[{"audio":""},{"text":"/pɒˈstɪəɹɪə/"}],"meanings":[{"partOfSpeech":"adjective","definitions":[{"definition":"Following in order or in time."}]}],"license":{"name":"CC BY-SA 3.0","url":"https://creativecommons.org/licenses/by-sa/3.0"},"sourceUrls":["https://en.wiktionary.org/wiki/posterior"]}]).to_string())
        } else {
            (404, "{}".into())
        }
    });
    let exhausted = serve(|_| (429, "{}".into()));
    core.call("providers.save", json!({"id":"free-dictionary","baseUrl":dictionary.url})).unwrap();
    core.call("providers.save", json!({"id":"mymemory","baseUrl":exhausted.url})).unwrap();
    // The word is in the dictionary although the translation service is out of quota.
    let partial = core.call("translate.run", json!({"text":"posterior","failureDetail":true})).unwrap();
    assert_eq!(partial["status"], "partial");
    assert!(partial["translated"].is_null());
    assert_eq!(partial["dictionary"]["phonetic"], "/pɒˈstɪəɹɪə/");
    assert_eq!(partial["dictionary"]["attribution"]["sourceUrls"][0], "https://en.wiktionary.org/wiki/posterior");
    assert_eq!(partial["warnings"][0]["code"], "translation-failed");
    assert_eq!(partial["warnings"][0]["category"], "quota");
    // A word hyphenated at a line end is looked up as the word it is.
    let again = core.call("translate.run", json!({"text":"pos-\nterior"})).unwrap();
    assert_eq!(again["dictionary"]["found"], true);
    assert_eq!(again["dictionary"]["cached"], true);
    assert_eq!(requests(&dictionary), 1, "the entry came from the cache");
    // `force` asks the dictionary again; the history lists translations only.
    core.call("translate.run", json!({"text":"posterior","force":true})).unwrap();
    assert_eq!(requests(&dictionary), 2);
    let history = core.call("translate.history", json!({})).unwrap();
    assert_eq!((history["total"].as_i64(), history["dictionaryEntries"].as_i64()), (Some(0), Some(1)));
    let cleared = core.call("translate.history", json!({"clear":true})).unwrap();
    assert_eq!((cleared["cleared"].as_i64(), cleared["dictionaryCleared"].as_i64()), (Some(0), Some(1)));
    // A service without a dictionary is not asked for one.
    core.call("settings.set", json!({"key":"translateDictionaryProvider","value":"mymemory"})).unwrap();
    let wrong = core.call("translate.run", json!({"text":"posterior","failureDetail":true})).unwrap();
    assert_eq!(wrong["status"], "failed");
    assert_eq!(wrong["warnings"][0]["code"], "dictionary-failed");
    assert_eq!(wrong["warnings"][0]["category"], "unsupported");
    // Switched off, no dictionary request is made.
    core.call("settings.set", json!({"key":"translateDictionaryProvider","value":"free-dictionary"})).unwrap();
    core.call("settings.set", json!({"key":"translateDictionary","value":false})).unwrap();
    assert!(core.call("translate.run", json!({"text":"posterior","failureDetail":true})).unwrap()["dictionary"].is_null());
    assert_eq!(requests(&dictionary), 2);
}

/// The text a fake MyMemory was asked to translate.
fn sent_text(request: &str) -> String {
    let path = request.lines().next().and_then(|line| line.split(' ').nth(1)).unwrap_or("/");
    url::Url::parse(&format!("http://localhost{path}")).ok().and_then(|url| url.query_pairs().find(|(key, _)| key == "q").map(|(_, value)| value.into_owned())).unwrap_or_default()
}
/// A fake MyMemory that returns what it was sent after a marker, so tokens come back as sent.
fn echo() -> FakeService {
    serve(|request| (200, json!({"responseStatus":200,"responseData":{"translatedText":format!("译 {}", sent_text(request))}}).to_string()))
}
fn last_sent(service: &FakeService) -> String {
    sent_text(service.seen.lock().unwrap().last().unwrap())
}

#[test]
fn glossary_terms_are_translated_as_the_user_decided() {
    let (_temp, core) = core();
    let service = echo();
    core.call("providers.save", json!({"id":"mymemory","baseUrl":service.url})).unwrap();
    core.call("settings.set", json!({"key":"translateGlossary","value":[
        {"en":"posterior","zh":"后验"},
        {"en":"posterior distribution","zh":"后验分布"},
        {"en":"ply","zh":"铺层"},
        {"en":"  ","zh":"没有英文的条目"},
        {"en":"QZX1QZ","zh":"占位符不是术语"},
        "not an entry"
    ]})).unwrap();
    // The service never sees the terms: whole words, any letter case, longest term first.
    let result = core.call("translate.run", json!({"text":"The Posterior distribution of ply strength differs from the posterior; posteriors and multiply are other words."})).unwrap();
    assert_eq!(last_sent(&service), "The QZX0QZ of QZX1QZ strength differs from the QZX2QZ ; posteriors and multiply are other words.");
    assert_eq!(result["translated"], "译 The 后验分布 of 铺层 strength differs from the 后验; posteriors and multiply are other words.");
    assert_eq!(result["glossaryApplied"], 3);
    assert_eq!(result["formulasProtected"], 0);
    assert_eq!(result["provider"]["id"], "mymemory");
    // Chinese to English uses the same entries the other way round.
    let reverse = core.call("translate.run", json!({"text":"铺层强度的后验分布与后验不同。"})).unwrap();
    assert_eq!(last_sent(&service), "QZX0QZ 强度的 QZX1QZ 与 QZX2QZ 不同。");
    assert_eq!(reverse["translated"], "译 ply 强度的 posterior distribution 与 posterior 不同。");
    assert_eq!(reverse["glossaryApplied"], 3);
    // Formulas keep their own tokens next to the terms.
    let formula = core.call("translate.run", json!({"text":"The posterior 𝑝(𝐲|𝐱) is Gaussian."})).unwrap();
    assert_eq!(last_sent(&service), "The QZX1QZ QZX0QZ is Gaussian.");
    assert_eq!(formula["translated"], "译 The 后验 𝑝(𝐲|𝐱) is Gaussian.");
    assert_eq!((formula["formulasProtected"].as_u64(), formula["glossaryApplied"].as_u64()), (Some(1), Some(1)));
    // A selection of terms and formulas alone is answered from the glossary: no request.
    let before = requests(&service);
    let alone = core.call("translate.run", json!({"text":"Posterior","dictionary":false})).unwrap();
    assert_eq!(alone["status"], "completed");
    assert_eq!(alone["translated"], "后验");
    assert_eq!(alone["provider"], json!({"id":"glossary","name":"术语表"}));
    assert_eq!(alone["cached"], false);
    let mixed = core.call("translate.run", json!({"text":"posterior distribution 𝑝(𝐲|𝐱)\n\n12.5 ± 0.3","dictionary":false})).unwrap();
    assert_eq!(mixed["translated"], "后验分布 𝑝(𝐲|𝐱)\n\n12.5 ± 0.3");
    assert_eq!(mixed["segments"].as_array().unwrap().len(), 2);
    assert_eq!(requests(&service), before);
    assert_eq!(core.call("translate.history", json!({})).unwrap()["total"], 3, "glossary answers are not cache entries");
}
#[test]
fn a_glossary_entry_with_formula_characters_is_not_used_in_either_direction() {
    // Formula protection takes Greek letters and math symbols out of the text before the
    // glossary is applied, so such a term can never match. The settings panel refuses the
    // entry; one that is stored anyway is not applied in the one direction it could be.
    let (_temp, core) = core();
    let service = echo();
    core.call("providers.save", json!({"id":"mymemory","baseUrl":service.url})).unwrap();
    core.call("settings.set", json!({"key":"translateGlossary","value":[
        {"en":"γ-ray","zh":"伽马射线"},
        {"en":"cost in $","zh":"美元成本"},
        {"en":"posterior","zh":"后验"}
    ]})).unwrap();
    let english = core.call("translate.run", json!({"text":"The γ-ray posterior is wide."})).unwrap();
    assert_eq!(last_sent(&service), "The QZX0QZ -ray QZX1QZ is wide.");
    assert_eq!((english["formulasProtected"].as_u64(), english["glossaryApplied"].as_u64()), (Some(1), Some(1)));
    let chinese = core.call("translate.run", json!({"text":"伽马射线的后验很宽，美元成本很高。"})).unwrap();
    assert_eq!(last_sent(&service), "伽马射线的 QZX0QZ 很宽，美元成本很高。");
    assert_eq!(chinese["glossaryApplied"], 1);
}
#[test]
fn a_cached_translation_is_only_reused_with_the_glossary_it_was_made_with() {
    let (_temp, core) = core();
    // Chinese around the tokens, as a real service returns it.
    let service = memory("其 QZX0QZ 很宽，与 QZX1QZ 不同。");
    core.call("providers.save", json!({"id":"mymemory","baseUrl":service.url})).unwrap();
    let glossary = |posterior: &str, extra: Value| {
        let mut entries = vec![json!({"en":"posterior","zh":posterior}), json!({"en":"prior","zh":"先验"})];
        entries.extend(extra.as_array().cloned().unwrap_or_default());
        core.call("settings.set", json!({"key":"translateGlossary","value":entries})).unwrap();
    };
    glossary("后验", json!([]));
    let sentence = "Its posterior is wide, unlike the prior.";
    let first = core.call("translate.run", json!({"text":sentence})).unwrap();
    // No spaces are left around a Chinese term between Chinese characters.
    assert_eq!(first["translated"], "其后验很宽，与先验不同。");
    assert_eq!(first["cached"], false);
    assert_eq!(core.call("translate.run", json!({"text":sentence})).unwrap()["cached"], true);
    // An entry that does not occur in the text leaves the cached translation valid.
    glossary("后验", json!([{"en":"likelihood","zh":"似然"}]));
    assert_eq!(core.call("translate.run", json!({"text":sentence})).unwrap()["cached"], true);
    assert_eq!(requests(&service), 1);
    // Another translation for a term that occurs does not.
    glossary("后验概率", json!([]));
    let changed = core.call("translate.run", json!({"text":sentence})).unwrap();
    assert_eq!(changed["cached"], false);
    assert_eq!(changed["translated"], "其后验概率很宽，与先验不同。");
    assert_eq!(requests(&service), 2);
    // Without a glossary the text is sent as it is and cached on its own.
    core.call("settings.set", json!({"key":"translateGlossary","value":[]})).unwrap();
    let plain = core.call("translate.run", json!({"text":sentence})).unwrap();
    assert_eq!(plain["cached"], false);
    assert_eq!(plain["glossaryApplied"], 0);
    assert_eq!(last_sent(&service), sentence);
    // A setting that is not a list is no glossary.
    core.call("settings.set", json!({"key":"translateGlossary","value":"posterior=后验"})).unwrap();
    assert_eq!(core.call("translate.run", json!({"text":sentence})).unwrap()["cached"], true);
}
#[test]
fn a_service_that_drops_the_tokens_is_reported_not_hidden() {
    let (_temp, core) = core();
    let service = memory("没有任何占位符的译文。");
    core.call("providers.save", json!({"id":"mymemory","baseUrl":service.url})).unwrap();
    core.call("settings.set", json!({"key":"translateGlossary","value":[{"en":"posterior","zh":"后验"}]})).unwrap();
    let result = core.call("translate.run", json!({"text":"The posterior with $x$ is wide."})).unwrap();
    // Protected first; the answer without tokens is not used, the text is sent again as it is.
    let seen: Vec<String> = service.seen.lock().unwrap().iter().map(|request| sent_text(request)).collect();
    assert_eq!(seen, vec!["The QZX1QZ with QZX0QZ is wide.", "The posterior with $x$ is wide."]);
    assert_eq!(result["status"], "completed");
    assert_eq!(result["translated"], "没有任何占位符的译文。");
    assert_eq!(result["warnings"][0]["code"], "tokens-dropped");
    assert!(text(&result["warnings"][0], "message").contains("请对照原文核对"));
    assert!(result["glossaryApplied"].is_null(), "how many terms were kept is unknown");
    // The cached copy carries the same warning.
    let again = core.call("translate.run", json!({"text":"The posterior with $x$ is wide."})).unwrap();
    assert_eq!(again["cached"], true);
    assert_eq!(again["warnings"][0]["code"], "tokens-dropped");
    assert_eq!(requests(&service), 2);
}

/// An invented key of a fake service; it must never show up in anything Core returns.
const LAB_KEY: &str = "lab-key-123456-not-real";
/// A fake OpenAI-compatible service. `mode` decides what it does next: `ok` answers with
/// the text it was sent after a marker, anything else is the refusal of that name.
fn chat_model(mode: Arc<Mutex<&'static str>>) -> FakeService {
    serve(move |request| {
        let sent: Value = request.split_once("\r\n\r\n").and_then(|(_, body)| serde_json::from_str(body).ok()).unwrap_or(Value::Null);
        let prompt = sent["messages"].as_array().and_then(|messages| messages.last()).map(|message| text(message, "content").to_string()).unwrap_or_default();
        let current: &str = *mode.lock().unwrap();
        match current {
            "401" => (401, json!({"error":{"message":format!("Incorrect API key provided: {LAB_KEY}")}}).to_string()),
            "429" => (429, json!({"error":{"message":"Rate limit reached"}}).to_string()),
            "500" => (500, json!({"error":{"message":"internal error"}}).to_string()),
            "empty" => (200, json!({"choices":[{"message":{"content":"  "}}]}).to_string()),
            _ => (200, json!({"choices":[{"message":{"content":format!("译 {prompt}")}}]}).to_string()),
        }
    })
}
#[test]
fn a_custom_model_translates_a_selection_and_each_failure_is_reported_as_what_it_is() {
    let (_temp, core) = core();
    let mode = Arc::new(Mutex::new("ok"));
    let service = chat_model(mode.clone());
    let base = format!("{}/v1", service.url);
    let save = |base: &str, model: &str| core.call("providers.save", json!({"id":"lab","type":"openai-compatible","name":"实验室模型","baseUrl":base,"defaultModel":model,"capabilities":["translate"]})).unwrap();
    save(&base, "m-1");
    // The default service of the workspace: the reader names no service of its own.
    core.call("settings.set", json!({"key":"translateProvider","value":"lab"})).unwrap();
    let run = |body: &str, force: bool| core.call("translate.run", json!({"text":body,"force":force,"failureDetail":true})).unwrap();
    // Two lines of a page with decimals, abbreviations, a unit and a relation.
    let selection = "The coefficient of variation was 0.085 (see Fig. 7 and Eq. 3).\nThe modulus was 71.5 GPa and the ratio a/b = 0.0042 at 23 C.";
    let rebuilt = selection.replace('\n', " ");
    // Not configured yet: the key is missing. Nothing is sent, and a retry would not help.
    let unconfigured = run(selection, false);
    assert_eq!((unconfigured["status"].as_str(), unconfigured["category"].as_str(), unconfigured["retryable"].as_bool()), (Some("failed"), Some("auth"), Some(false)), "{unconfigured}");
    assert!(text(&unconfigured, "message").contains("尚未填写密钥"), "{unconfigured}");
    assert_eq!(unconfigured["provider"], json!({"id":"lab","name":"实验室模型"}));
    assert_eq!(requests(&service), 0);
    core.call("providers.secret.set", json!({"id":"lab","value":LAB_KEY})).unwrap();
    // One paragraph is one request; the numbers arrive and come back as they were selected.
    let done = run(selection, false);
    assert_eq!(done["status"], "completed");
    assert_eq!(done["translated"], format!("译 {rebuilt}"));
    assert_eq!(done["segments"], json!([{"text":rebuilt,"translated":format!("译 {rebuilt}")}]));
    assert_eq!(done["provider"], json!({"id":"lab","name":"实验室模型"}));
    assert_eq!((done["cached"].as_bool(), done["formulasProtected"].as_u64()), (Some(false), Some(0)));
    assert_eq!(requests(&service), 1);
    let sent = service.seen.lock().unwrap()[0].clone();
    assert!(sent.starts_with("POST /v1/chat/completions "), "{sent}");
    assert!(sent.to_lowercase().contains(&format!("authorization: bearer {LAB_KEY}")), "the key goes to the service in the header");
    assert!(sent.contains("\"model\":\"m-1\"") && sent.contains(&rebuilt), "{sent}");
    assert_eq!(run(selection, false)["cached"], true);
    assert_eq!(requests(&service), 1, "a cached translation makes no request");
    // Each refusal is reported as what it is, and none is passed off as a translation.
    for (state, category, retryable, wording) in [("401", "auth", false, "拒绝了凭据"), ("429", "quota", true, "额度"), ("500", "service", true, "服务端出错"), ("empty", "service", true, "没有返回译文")] {
        *mode.lock().unwrap() = state;
        let failed = run(selection, true);
        assert_eq!((failed["status"].as_str(), failed["category"].as_str(), failed["retryable"].as_bool()), (Some("failed"), Some(category), Some(retryable)), "{state}: {failed}");
        assert!(text(&failed, "message").contains(wording), "{state}: {failed}");
        assert!(failed["translated"].is_null() && failed["segments"].as_array().is_some_and(Vec::is_empty), "{state}: {failed}");
        assert_eq!(text(&failed["provider"], "name"), "实验室模型");
        assert!(!failed.to_string().contains(LAB_KEY), "{state}: {failed}");
    }
    assert_eq!(requests(&service), 5);
    // Asking again and failing does not remove the translation that was kept before.
    *mode.lock().unwrap() = "ok";
    assert_eq!(run(selection, false)["cached"], true);
    // A configuration that cannot work says so before anything is sent.
    save(&base, "");
    let no_model = run("Another sentence.", false);
    assert_eq!((no_model["status"].as_str(), no_model["category"].as_str(), no_model["retryable"].as_bool()), (Some("failed"), Some("config"), Some(false)), "{no_model}");
    assert!(text(&no_model, "message").contains("默认模型"), "{no_model}");
    // Nothing listens at the address: a network failure, which trying again may fix. A
    // service on this computer is asked directly, so a proxy configured for the process
    // cannot turn this into an error page of its own (HTTP 502, "the service is broken").
    save("http://127.0.0.1:1/v1", "m-1");
    let unreachable = run("Another sentence.", false);
    assert_eq!((unreachable["status"].as_str(), unreachable["category"].as_str(), unreachable["retryable"].as_bool()), (Some("failed"), Some("network"), Some(true)), "{unreachable}");
    assert!(text(&unreachable, "message").contains("无法连接 实验室模型"), "{unreachable}");
    // The default service was removed from the API services.
    core.call("providers.delete", json!({"id":"lab"})).unwrap();
    let removed = run("Another sentence.", false);
    assert_eq!((removed["status"].as_str(), removed["category"].as_str()), (Some("failed"), Some("config")), "{removed}");
    assert!(text(&removed, "message").contains("未找到 API 服务"), "{removed}");
    assert_eq!(requests(&service), 5, "none of these reached the service");
    assert_eq!(core.call("translate.history", json!({})).unwrap()["total"], 1, "failures are not kept as translations");
}
#[test]
fn a_service_that_answers_too_late_is_a_timeout_and_nothing_is_kept() {
    let (_temp, core) = core();
    let service = serve(|_| {
        std::thread::sleep(Duration::from_secs(5));
        (200, json!({"choices":[{"message":{"content":"迟到的译文"}}]}).to_string())
    });
    // Three seconds is the shortest time a service can be given.
    core.call("providers.save", json!({"id":"lab","type":"openai-compatible","name":"实验室模型","baseUrl":format!("{}/v1", service.url),"defaultModel":"m-1","timeoutSeconds":3,"capabilities":["translate"]})).unwrap();
    core.call("providers.secret.set", json!({"id":"lab","value":LAB_KEY})).unwrap();
    let started = Instant::now();
    let late = core.call("translate.run", json!({"text":"A sentence.","provider":"lab","failureDetail":true})).unwrap();
    assert!(started.elapsed() < Duration::from_secs(5), "the request was given up before the service answered");
    assert_eq!((late["status"].as_str(), late["category"].as_str(), late["retryable"].as_bool()), (Some("failed"), Some("timeout"), Some(true)), "{late}");
    assert!(text(&late, "message").contains("超时") && late["translated"].is_null(), "{late}");
    assert_eq!(requests(&service), 1);
    assert_eq!(core.call("translate.history", json!({})).unwrap()["total"], 0);
}
