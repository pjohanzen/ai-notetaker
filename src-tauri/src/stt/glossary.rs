//! What each speech engine gets from the glossary. Terms arrive newest first. Each engine takes
//! as many as it safely can: a term that does not fit is skipped, never cut.

pub(crate) const DEEPGRAM_MAX_KEYTERMS: usize = 50;
/// Deepgram names no URL limit, so this one is ours. Counts the whole `&keyterm=…` text.
pub(crate) const DEEPGRAM_MAX_ENCODED_CHARS: usize = 2_000;
/// Whisper keeps only about 224 tokens of a prompt.
pub(crate) const WHISPER_PROMPT_MAX_CHARS: usize = 600;

const PROMPT_LEAD: &str = "This conversation may mention ";

/// The `&keyterm=…` part of a Deepgram URL, one parameter per term. Empty for a model that would
/// reject it. Never `keywords`, which Nova-3 does not have.
pub(crate) fn keyterm_query(model: &str, terms: &[String]) -> String {
    let mut query = String::new();
    if !takes_keyterm(model) {
        return query;
    }
    let mut count = 0;
    for term in terms.iter().filter(|term| !term.trim().is_empty()) {
        if count == DEEPGRAM_MAX_KEYTERMS {
            break;
        }
        let parameter = format!("&keyterm={}", encode_query_value(term.trim()));
        if query.len() + parameter.len() <= DEEPGRAM_MAX_ENCODED_CHARS {
            query.push_str(&parameter);
            count += 1;
        }
    }
    query
}

/// Nova-3 and Flux. Older models refuse a request that carries `keyterm`.
fn takes_keyterm(model: &str) -> bool {
    let model = model.trim().to_ascii_lowercase();
    ["nova-3", "flux"].iter().any(|family| {
        model
            .strip_prefix(family)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
    })
}

/// Percent-encodes a query parameter value per RFC 3986 unreserved characters.
pub(crate) fn encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

/// The terms that go into Whisper's prompt: the newest ones that fit. A term with a control
/// character never does: a NUL would not survive the C string.
pub(crate) fn prompt_terms(terms: &[String]) -> Vec<String> {
    // The lead-in and the final full stop.
    let mut chars = PROMPT_LEAD.chars().count() + 1;
    let mut chosen: Vec<String> = Vec::new();
    for term in terms {
        let term = term.trim();
        if term.is_empty() || term.chars().any(char::is_control) {
            continue;
        }
        let added = term.chars().count() + if chosen.is_empty() { 0 } else { 2 };
        if chars + added <= WHISPER_PROMPT_MAX_CHARS {
            chars += added;
            chosen.push(term.to_owned());
        }
    }
    chosen
}

/// A short sentence listing what [`prompt_terms`] chose. The newest term is named last: if the
/// model's own limit cuts a prompt, it cuts the beginning.
pub(crate) fn prompt_sentence(chosen: &[String]) -> Option<String> {
    if chosen.is_empty() {
        return None;
    }
    let listed: Vec<&str> = chosen.iter().rev().map(String::as_str).collect();
    Some(format!("{PROMPT_LEAD}{}.", listed.join(", ")))
}

/// Whether `text` is nothing but the prompt handed back: whole terms from it, perhaps with words
/// of its own sentence. Whisper does this on audio without speech.
pub(crate) fn repeats_prompt(text: &str, chosen: &[String]) -> bool {
    let said = words(text);
    if said.is_empty() || chosen.is_empty() {
        return false;
    }
    let lead = words(PROMPT_LEAD);
    let terms: Vec<Vec<String>> = chosen
        .iter()
        .map(|term| words(term))
        .filter(|term| !term.is_empty())
        .collect();

    // `reached[i]` says how the first `i` words can be made from terms and filler: not at all,
    // from filler alone, or with at least one term.
    #[derive(Clone, Copy, PartialEq, PartialOrd)]
    enum Reached {
        No,
        Filler,
        Term,
    }
    let mut reached = vec![Reached::No; said.len() + 1];
    reached[0] = Reached::Filler;
    for start in 0..said.len() {
        let so_far = reached[start];
        if so_far == Reached::No {
            continue;
        }
        if said[start] == "and" || lead.contains(&said[start]) {
            let next = &mut reached[start + 1];
            if *next < so_far {
                *next = so_far;
            }
        }
        for term in &terms {
            if said[start..].starts_with(term) {
                reached[start + term.len()] = Reached::Term;
            }
        }
    }
    reached[said.len()] == Reached::Term || said == lead
}

/// Lower-case runs of letters and digits.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(terms: &[&str]) -> Vec<String> {
        terms.iter().map(|term| (*term).to_owned()).collect()
    }

    fn decode(encoded: &str) -> String {
        let mut bytes = Vec::new();
        let mut rest = encoded.bytes();
        while let Some(byte) = rest.next() {
            if byte == b'%' {
                let hex = [rest.next().unwrap(), rest.next().unwrap()];
                bytes.push(u8::from_str_radix(std::str::from_utf8(&hex).unwrap(), 16).unwrap());
            } else {
                bytes.push(byte);
            }
        }
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn keyterms_are_one_encoded_parameter_each_and_never_keywords() {
        let terms = owned(&["AT&T", "C# & F+", "a b=c", "🚀 Zürich", "model=nova-2"]);
        let query = keyterm_query("nova-3", &terms);
        let decoded: Vec<String> = query
            .split('&')
            .skip(1)
            .map(|parameter| {
                let (name, value) = parameter.split_once('=').unwrap();
                assert_eq!(name, "keyterm");
                decode(value)
            })
            .collect();
        assert_eq!(decoded, terms);
        assert!(!query.contains("keywords"));
        assert!(!query.contains(['#', '+', ' ']));
    }

    #[test]
    fn only_nova_3_and_flux_get_keyterms() {
        let terms = owned(&["Acme"]);
        for model in [
            "nova-3",
            "nova-3-medical",
            "flux",
            "flux-general-en",
            "Nova-3",
        ] {
            assert_eq!(keyterm_query(model, &terms), "&keyterm=Acme", "{model}");
        }
        for model in [
            "nova-2", "nova", "enhanced", "base", "nova-30", "fluxed", "",
        ] {
            assert_eq!(keyterm_query(model, &terms), "", "{model}");
        }
    }

    #[test]
    fn keyterms_stop_at_fifty_and_skip_what_does_not_fit() {
        let many: Vec<String> = (0..80).map(|index| format!("t{index}")).collect();
        let query = keyterm_query("nova-3", &many);
        assert_eq!(query.matches("&keyterm=").count(), DEEPGRAM_MAX_KEYTERMS);
        assert!(query.ends_with("&keyterm=t49"));

        // 60 emoji encode to 720 characters each, so only two fit; the short term after the
        // ones that do not still goes in, and no term is cut.
        let mut long: Vec<String> = (0..5).map(|_| "🚀".repeat(60)).collect();
        long.push("tail".into());
        let query = keyterm_query("nova-3", &long);
        assert!(query.len() <= DEEPGRAM_MAX_ENCODED_CHARS);
        let values: Vec<String> = query.split("&keyterm=").skip(1).map(decode).collect();
        assert_eq!(values, [long[0].clone(), long[1].clone(), "tail".into()]);
    }

    #[test]
    fn the_whisper_prompt_is_bounded_keeps_the_newest_and_never_carries_nul() {
        assert_eq!(prompt_sentence(&prompt_terms(&[])), None);
        assert_eq!(
            prompt_sentence(&prompt_terms(&owned(&["newest", "bad\0term", "oldest"]))),
            Some("This conversation may mention oldest, newest.".into())
        );

        let terms: Vec<String> = (0..200)
            .map(|index| format!("Übername number {index:03}"))
            .collect();
        let chosen = prompt_terms(&terms);
        let sentence = prompt_sentence(&chosen).unwrap();
        assert!(sentence.chars().count() <= WHISPER_PROMPT_MAX_CHARS);
        assert!(sentence.chars().count() > WHISPER_PROMPT_MAX_CHARS - 30);
        assert!(sentence.ends_with("Übername number 000."), "newest last");
        assert_eq!(chosen, terms[..chosen.len()], "newest first, none cut");
    }

    #[test]
    fn an_echoed_prompt_is_recognised_and_real_speech_is_not() {
        let chosen = prompt_terms(&owned(&["Project Falcon", "Acme", "C++"]));
        for echo in [
            "Acme.",
            "acme, Project Falcon",
            "Project Falcon, C++, and Acme.",
            "This conversation may mention C++, Acme.",
            "This conversation may mention",
            "May mention Acme",
        ] {
            assert!(repeats_prompt(echo, &chosen), "{echo}");
        }
        for speech in [
            "Acme signed the contract.",
            "Project",
            "Falcon Project",
            "This",
            "and",
            "We may.",
            "",
            "...",
        ] {
            assert!(!repeats_prompt(speech, &chosen), "{speech}");
        }
        assert!(!repeats_prompt("Acme", &[]));
    }
}
