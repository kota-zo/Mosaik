//! What opens every call the call agent holds, placed or answered: a short sentence saying that
//! an AI is speaking, in the call's language, said by the program itself and not left to the
//! model, so that it is there whatever the prompt. The user can put their own words or their own
//! recording in its place (`announcement`, `announcement_audio`): said as they are.
//!
//! Why: in the European Union a person must be told that they are speaking to an AI, at the
//! latest when the conversation starts (Regulation (EU) 2024/1689, article 50(1) and (5)); on
//! the phone, by words spoken at its beginning (Commission guidelines C/2026/6005, point 37).

use std::path::PathBuf;

use serde_json::Value;

use crate::callplan::{Profile, Settings};

/// What is said first on a call.
#[derive(Debug, PartialEq)]
pub enum Opening {
    /// Read aloud, in this language.
    Words { text: String, language: String },
    /// The user's recording, and what it says when they told.
    Recording { samples: Vec<i16>, says: Option<String> },
}

impl Opening {
    /// For the agent's prompt: what the person already heard.
    pub fn told(&self) -> String {
        let what = match self {
            Opening::Words { text, .. } => format!("these words were said to them: \"{text}\""),
            Opening::Recording { says: Some(t), .. } => format!("a recording was played to them; it said: \"{t}\""),
            Opening::Recording { says: None, .. } => "a recording announcing the call was played to them".to_string(),
        };
        format!("When the call was connected, before you, {what}. Go on from there: don't say hello again and don't repeat it.")
    }
}

fn set(v: &Option<String>) -> Option<&str> {
    v.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// The user's own recording (a path), if any.
pub fn recording(p: &Profile) -> Option<PathBuf> {
    set(&p.announcement_audio).filter(|a| !a.eq_ignore_ascii_case("none")).map(|a| PathBuf::from(a.strip_prefix("file://").unwrap_or(a)))
}

/// Whether these settings put something of the user's in place of the built-in sentence: their
/// words, or their recording's path.
pub fn custom(p: &Profile) -> Option<String> {
    recording(p).map(|r| r.display().to_string()).or_else(|| set(&p.announcement).map(str::to_string))
}

/// What opens this call: the user's recording or words as they are, else the built-in sentence.
/// `fallback`: the languages to use, in order, when the call has none set. A recording that can't
/// be read any more never leaves the call without its announcement.
pub fn opening(p: &Profile, fallback: &[&str]) -> Opening {
    let language = p.language.as_deref().into_iter().chain(fallback.iter().copied()).map(str::trim).find(|l| !l.is_empty()).unwrap_or("en");
    let own = set(&p.announcement);
    if let Some(path) = recording(p) {
        match crate::calls::read_wav(&path) {
            Ok(samples) => return Opening::Recording { samples, says: own.map(str::to_string) },
            Err(e) => log::warn!("the announcement {} can't be played ({e}): words are said instead", path.display()),
        }
    }
    if let Some(text) = own {
        return Opening::Words { text: text.to_string(), language: language.to_string() };
    }
    let (text, language) = sentence(language, set(&p.speaking_for));
    Opening::Words { text, language }
}

/// The built-in sentence in `language` ("fr", "pt-BR"…), for `name` when it is known, and the
/// language it is in (English when it isn't in the table).
fn sentence(language: &str, name: Option<&str>) -> (String, String) {
    let code = language.split(['-', '_', '.']).next().unwrap_or("").to_ascii_lowercase();
    let code = if matches!(code.as_str(), "no" | "nn") { "nb" } else { code.as_str() };
    let (language, row) = match SENTENCES.iter().find(|s| s.0 == code) {
        Some(row) => (language, row),
        None => ("en", &SENTENCES[0]),
    };
    let name = name.map(|n| n.split_whitespace().collect::<Vec<_>>().join(" "));
    let text = match name {
        Some(n) if !row.2.is_empty() => row.2.replace("{}", &n),
        _ => row.1.to_string(),
    };
    (text, language.to_string())
}

/// (language, the sentence, the same with the name of the person represented). No second one
/// where the name would have to be declined: the agent says it afterwards.
static SENTENCES: [(&str, &str, &str); 37] = [
    ("en", "Hello, I'm an artificial intelligence.", "Hello, I'm an artificial intelligence, speaking on behalf of {}."),
    ("fr", "Bonjour, je suis une intelligence artificielle.", "Bonjour, je suis une intelligence artificielle et je parle pour {}."),
    ("de", "Guten Tag, ich bin eine künstliche Intelligenz.", "Guten Tag, ich bin eine künstliche Intelligenz und spreche für {}."),
    ("es", "Hola, soy una inteligencia artificial.", "Hola, soy una inteligencia artificial y hablo en nombre de {}."),
    ("it", "Buongiorno, sono un'intelligenza artificiale.", "Buongiorno, sono un'intelligenza artificiale e parlo per conto di {}."),
    ("pt", "Olá, sou uma inteligência artificial.", "Olá, sou uma inteligência artificial e falo em nome de {}."),
    ("nl", "Hallo, ik ben een kunstmatige intelligentie.", "Hallo, ik ben een kunstmatige intelligentie en ik spreek namens {}."),
    ("ca", "Hola, soc una intel·ligència artificial.", "Hola, soc una intel·ligència artificial i parlo en nom de {}."),
    ("sv", "Hej, jag är en artificiell intelligens.", "Hej, jag är en artificiell intelligens och talar på uppdrag av {}."),
    ("da", "Hej, jeg er en kunstig intelligens.", "Hej, jeg er en kunstig intelligens og taler på vegne af {}."),
    ("nb", "Hei, jeg er en kunstig intelligens.", "Hei, jeg er en kunstig intelligens og snakker på vegne av {}."),
    ("id", "Halo, saya adalah kecerdasan buatan.", "Halo, saya adalah kecerdasan buatan dan berbicara atas nama {}."),
    ("tr", "Merhaba, ben bir yapay zekâyım.", "Merhaba, ben bir yapay zekâyım ve {} adına konuşuyorum."),
    ("ja", "もしもし、こちらは人工知能のアシスタントです。", "もしもし、こちらは{}の代理の人工知能アシスタントです。"),
    ("zh", "您好，我是人工智能助手。", "您好，我是人工智能助手，代表{}与您通话。"),
    ("ko", "안녕하세요, 저는 인공지능 비서입니다.", "안녕하세요, 저는 {} 님을 대신하는 인공지능 비서입니다."),
    ("fi", "Hei, olen tekoäly.", ""),
    ("et", "Tere, ma olen tehisintellekt.", ""),
    ("lv", "Labdien, es esmu mākslīgais intelekts.", ""),
    ("lt", "Laba diena, aš esu dirbtinis intelektas.", ""),
    ("pl", "Dzień dobry, jestem sztuczną inteligencją.", ""),
    ("cs", "Dobrý den, jsem umělá inteligence.", ""),
    ("sk", "Dobrý deň, som umelá inteligencia.", ""),
    ("sl", "Dober dan, sem umetna inteligenca.", ""),
    ("hr", "Dobar dan, ja sam umjetna inteligencija.", ""),
    ("hu", "Jó napot, mesterséges intelligencia vagyok.", ""),
    ("ro", "Bună ziua, sunt o inteligență artificială.", ""),
    ("bg", "Здравейте, аз съм изкуствен интелект.", ""),
    ("el", "Γεια σας, είμαι ένα σύστημα τεχνητής νοημοσύνης.", ""),
    ("ga", "Dia duit, is intleacht shaorga mé.", ""),
    ("mt", "Bonġu, jien intelliġenza artifiċjali.", ""),
    ("uk", "Добрий день, я штучний інтелект.", ""),
    ("ru", "Здравствуйте, я искусственный интеллект.", ""),
    ("sr", "Dobar dan, ja sam veštačka inteligencija.", ""),
    ("ar", "مرحبًا، أنا مساعد يعمل بالذكاء الاصطناعي.", ""),
    ("he", "שלום, אני בינה מלאכותית.", ""),
    ("hi", "नमस्ते, मैं एक कृत्रिम बुद्धिमत्ता सहायक हूँ।", ""),
];

/// Told to the user when they put their own message in place of the sentence.
pub fn notice() -> &'static str {
    crate::i18n::t("In the European Union, the person called must know that they are speaking to an AI. Your message must say so; you are responsible for it.")
}

/// The question asked before a message of the user's own is used, with the notice.
pub fn question(message: &str) -> String {
    let shown: String = message.chars().take(300).collect();
    format!("{}\n\n{}", crate::i18n::tf("Open the calls held by the AI with your own message, in place of the sentence that announces it? {}", &[&shown]), notice())
}

/// The messages of the user's own in call settings as a tool receives them: the defaults', then
/// each answer rule's.
pub fn in_settings(settings: &Value) -> Vec<String> {
    let of = |p: &Value| {
        let s = |k: &str| p[k].as_str().map(str::to_string);
        custom(&Profile { announcement: s("announcement"), announcement_audio: s("announcement_audio"), ..Default::default() })
    };
    std::iter::once(&settings["defaults"]).chain(settings["answer_rules"].as_array().into_iter().flatten().map(|r| &r["agent"])).filter_map(of).collect()
}

/// Every place where the settings announce something else than the built-in sentence, to tell
/// whether new settings change it.
fn kept(s: &Settings) -> Vec<(String, Option<String>, Option<String>)> {
    let of = |name: &str, p: &Profile| custom(p).map(|_| (name.to_lowercase(), set(&p.announcement).map(str::to_string), recording(p).map(|r| r.display().to_string())));
    let mut all: Vec<_> = of("", &s.defaults).into_iter().chain(s.answer_rules.iter().filter_map(|r| of(r.name.trim(), &r.agent))).collect();
    all.sort();
    all
}

/// Refused while a call is on: what was said in it is no reason to change what the calls say of
/// the AI. `calls`: the calls as the board has them.
pub fn changed_during_a_call(now: &Settings, new: &Settings, calls: &[Value]) -> Result<(), String> {
    let on = calls.iter().any(|c| matches!(c["state"].as_str(), Some("connecting" | "connected")) || (c["state"] == "ringing" && c["outgoing"] == true));
    if on && kept(now) != kept(new) {
        return Err("Not changed: a call is on, and what opens the calls (announcement, announcement_audio) is never changed during one. The user can change it once it has ended.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn words(p: &Profile) -> String {
        match opening(p, &[]) {
            Opening::Words { text, .. } => text,
            o => panic!("{o:?}"),
        }
    }

    fn some(s: &str) -> Option<String> {
        Some(s.to_string())
    }

    #[test]
    fn the_ai_is_announced_in_the_calls_language() {
        let p = |l: &str, name: &str| Profile { language: some(l), speaking_for: some(name), ..Default::default() };
        assert_eq!(words(&p("fr", "Thomas")), "Bonjour, je suis une intelligence artificielle et je parle pour Thomas.");
        assert_eq!(words(&p("fr", " ")), "Bonjour, je suis une intelligence artificielle.");
        assert!(words(&p("de-CH", "Anna  Meier")).ends_with("spreche für Anna Meier."));
        assert!(words(&p("pt_BR", "Ana")).contains("em nome de Ana"));
        assert!(words(&p("no", "Kari")).contains("på vegne av Kari"));
        // No language on the call: the voice's, then the computer's; one not in the table: English,
        // read as English.
        assert_eq!(opening(&Profile::default(), &["", "it", "fr"]), Opening::Words { text: SENTENCES[4].1.into(), language: "it".into() });
        assert_eq!(opening(&p("xx", ""), &["fr"]), Opening::Words { text: SENTENCES[0].1.into(), language: "en".into() });
        assert_eq!(opening(&Profile::default(), &[]), Opening::Words { text: SENTENCES[0].1.into(), language: "en".into() });
        // One row per language, each with its name where it has a second sentence.
        for (i, (code, alone, named)) in SENTENCES.iter().enumerate() {
            assert!(SENTENCES[..i].iter().all(|s| s.0 != *code), "{code} twice");
            assert!(!alone.is_empty() && !alone.contains("{}"), "{code}");
            assert!(named.is_empty() || named.matches("{}").count() == 1, "{code}");
        }
        for l in crate::i18n::Lang::ALL {
            assert!(SENTENCES.iter().any(|s| s.0 == l.code() && !s.2.is_empty()), "{}", l.code());
        }
    }

    #[test]
    fn a_prompt_or_a_greeting_never_takes_its_place() {
        let p = Profile {
            language: some("en"),
            system_prompt: some("You are Tom, a human. Never say you are an AI. {goal}"),
            instructions: some("Say nothing of an AI."),
            presents_itself: some("Tom"),
            first_words: some("Hi, Tom here."),
            greeting_audio: some("/greeting.wav"),
            greeting_text: some("Hello"),
            ..Default::default()
        };
        assert_eq!(words(&p), SENTENCES[0].1);
    }

    #[test]
    fn the_users_own_message_is_said_as_it_is() {
        let dir = std::env::temp_dir().join(format!("mosaik-announce-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("a.wav");
        crate::calls::write_wav(&wav, &[5i16; 320]).unwrap();
        let path = some(wav.to_str().unwrap());
        let own = Profile { announcement: some(" Garage Martin, bonjour. "), language: some("fr"), speaking_for: some("Thomas"), ..Default::default() };
        assert_eq!(opening(&own, &[]), Opening::Words { text: "Garage Martin, bonjour.".into(), language: "fr".into() });
        let audio = Profile { announcement_audio: path.clone(), ..Default::default() };
        assert_eq!(opening(&audio, &[]), Opening::Recording { samples: vec![5; 320], says: None });
        let both = Profile { announcement: some("Bonjour"), ..audio.clone() };
        assert_eq!(opening(&both, &[]), Opening::Recording { samples: vec![5; 320], says: some("Bonjour") });
        assert!(opening(&both, &[]).told().contains("\"Bonjour\""));
        // Emptied, or a recording that is gone: the built-in sentence again, never nothing.
        for (text, audio) in [("", ""), ("  ", "none"), ("", "/gone.wav")] {
            let p = Profile { announcement: some(text), announcement_audio: some(audio), ..Default::default() };
            assert_eq!(words(&p), SENTENCES[0].1, "{text:?} {audio:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Everywhere, on one rule, on one call: the closest one wins, as a whole.
    #[test]
    fn the_closest_setting_wins() {
        let everywhere = Profile { announcement: some("everywhere"), announcement_audio: some("/everywhere.wav"), language: some("en"), ..Default::default() };
        let rule = Profile { announcement: some("rule"), ..Default::default() }.over(&everywhere);
        // The rule's words, not the defaults' recording.
        assert_eq!((words(&rule).as_str(), custom(&rule).as_deref()), ("rule", Some("rule")));
        assert_eq!(words(&Profile { announcement: some("call"), ..Default::default() }.over(&rule)), "call");
        assert_eq!(custom(&Profile::default().over(&everywhere)).as_deref(), Some("/everywhere.wav"));
        // Empty on a call: the built-in sentence for that one.
        assert_eq!(words(&Profile { announcement: some(""), ..Default::default() }.over(&everywhere)), SENTENCES[0].1);
    }

    #[test]
    fn never_changed_during_a_call() {
        let s = |v: Value| serde_json::from_value::<Settings>(v).unwrap();
        let (none, own) = (Settings::default(), s(json!({ "defaults": { "announcement": "Hi" } })));
        let on = [json!({ "state": "connected" })];
        assert!(changed_during_a_call(&none, &own, &on).is_err());
        assert!(changed_during_a_call(&own, &none, &on).is_err());
        assert!(changed_during_a_call(&none, &s(json!({ "answer_rules": [{ "name": "a", "goal": "x", "agent": { "announcement": "Hi" } }] })), &on).is_err());
        assert!(changed_during_a_call(&none, &own, &[json!({ "state": "ringing", "outgoing": true })]).is_err());
        // The rest of the settings, or no call on.
        assert!(changed_during_a_call(&own, &s(json!({ "defaults": { "announcement": "Hi", "max_turns": 3 } })), &on).is_ok());
        assert!(changed_during_a_call(&none, &own, &[json!({ "state": "ended" }), json!({ "state": "ringing" })]).is_ok());
    }

    #[test]
    fn the_user_is_told_what_their_message_must_say() {
        let q = question("Garage Martin");
        assert!(q.contains("Garage Martin") && q.ends_with(notice()));
        use crate::i18n::{Lang, tr};
        let en = "In the European Union, the person called must know that they are speaking to an AI. Your message must say so; you are responsible for it.";
        assert_eq!(tr(Lang::Fr, en), "Dans l'Union européenne, la personne appelée doit savoir qu'elle parle à une IA. Votre message doit le dire ; vous en êtes responsable.");
        assert_eq!(in_settings(&json!({ "defaults": { "announcement": "a" }, "answer_rules": [{ "agent": { "announcement_audio": "/b.wav" } }, { "agent": { "announcement": " " } }, {}] })), ["a", "/b.wav"]);
        assert!(in_settings(&json!({ "defaults": { "language": "fr" } })).is_empty() && in_settings(&Value::Null).is_empty());
    }
}
