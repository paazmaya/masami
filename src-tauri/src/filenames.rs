use crate::error::{AppError, AppResult};
use jiff::Zoned;
use serde::Serialize;
use uuid::Uuid;

pub const VARIABLE_IDS: [&str; 6] = ["date", "time", "datetime", "language", "timestamp", "uuid"];

#[derive(Clone, Debug)]
pub struct RecordingNameData {
    pub job_id: Uuid,
    pub started_at: Zoned,
    pub language: String,
}

pub fn parse_recording_time(value: &str) -> AppResult<Zoned> {
    Zoned::strptime("%Y-%m-%dT%H:%M:%S%:z", value)
        .map_err(|_| AppError::new("recordingTimeInvalid"))
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FilenameIssue {
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variable_id: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Completion {
    pub replace_start_utf16: usize,
    pub replace_end_utf16: usize,
    pub suggestions: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateInspection {
    pub variable_ids: Vec<String>,
    pub issues: Vec<FilenameIssue>,
    pub preview: Option<String>,
    pub completion: Option<Completion>,
}

pub fn inspect(
    template: &str,
    caret_utf16: usize,
    data: &RecordingNameData,
) -> AppResult<TemplateInspection> {
    let caret = utf16_to_byte(template, caret_utf16)?;
    let validation = validate_template(template);
    let completion = completion(template, caret);
    let preview = if validation.is_empty() {
        Some(render(template, data)?)
    } else {
        None
    };
    Ok(TemplateInspection {
        variable_ids: VARIABLE_IDS.map(str::to_owned).into(),
        issues: validation,
        preview,
        completion,
    })
}

pub fn validate(template: &str) -> AppResult<()> {
    let issues = validate_template(template);
    if let Some(issue) = issues.first() {
        return Err(AppError::with_context(
            "invalidFilenameTemplate",
            [("issue".into(), issue.code.clone())],
        ));
    }
    Ok(())
}

pub fn render(template: &str, data: &RecordingNameData) -> AppResult<String> {
    validate(template)?;
    let mut rendered = String::with_capacity(template.len() + 32);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        rendered.push_str(&rest[..open]);
        rest = &rest[open + 1..];
        let close = rest
            .find('}')
            .ok_or_else(|| AppError::new("invalidFilenameTemplate"))?;
        let variable = &rest[..close];
        let value = match variable {
            "date" => data.started_at.strftime("%Y-%m-%d").to_string(),
            "time" => data.started_at.strftime("%H%M%S").to_string(),
            "datetime" => data.started_at.strftime("%Y-%m-%d_%H%M%S").to_string(),
            "language" => data.language.clone(),
            "timestamp" => data.started_at.timestamp().as_second().to_string(),
            "uuid" => data.job_id.to_string(),
            _ => return Err(AppError::new("invalidFilenameTemplate")),
        };
        rendered.push_str(&value);
        rest = &rest[close + 1..];
    }
    rendered.push_str(rest);
    validate_rendered(&rendered)?;
    Ok(rendered)
}

pub fn validate_rendered(name: &str) -> AppResult<()> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.ends_with(['.', ' '])
        || name
            .chars()
            .any(|character| character.is_control() || "<>:\"/\\|?*".contains(character))
    {
        return Err(AppError::new("invalidOutputFilename"));
    }
    let stem = name.split('.').next().unwrap_or_default();
    let upper = stem.to_ascii_uppercase();
    let reserved = matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if reserved {
        return Err(AppError::new("reservedOutputFilename"));
    }
    #[cfg(unix)]
    if name.len() > 240 {
        return Err(AppError::new("filenameTooLong"));
    }
    #[cfg(windows)]
    if name.encode_utf16().count() > 240 {
        return Err(AppError::new("filenameTooLong"));
    }
    Ok(())
}

fn validate_template(template: &str) -> Vec<FilenameIssue> {
    let mut issues = Vec::new();
    if template.is_empty() {
        issues.push(issue("emptyTemplate", None));
    }
    if template.contains("..")
        || template.contains(['/', '\\'])
        || template.chars().any(char::is_control)
    {
        issues.push(issue("unsafePathCharacters", None));
    }

    let mut position = 0;
    while position < template.len() {
        let rest = &template[position..];
        let Some(next_open) = rest.find('{') else {
            if rest.contains('}') {
                issues.push(issue("unmatchedBrace", None));
            }
            break;
        };
        let open = position + next_open;
        if template[open + 1..].contains('{') {
            // A second opening brace is caught as another token unless nesting precedes a close.
        }
        let Some(relative_close) = template[open + 1..].find('}') else {
            issues.push(issue("unmatchedBrace", None));
            break;
        };
        let close = open + 1 + relative_close;
        let variable = &template[open + 1..close];
        if !VARIABLE_IDS.contains(&variable) {
            issues.push(issue("unknownVariable", Some(variable.to_owned())));
        }
        if variable.contains('{') {
            issues.push(issue("nestedToken", None));
        }
        position = close + 1;
    }
    issues
}

fn completion(template: &str, caret: usize) -> Option<Completion> {
    let before = &template[..caret];
    let open = before.rfind('{')?;
    if template[open..caret].contains('}') {
        return None;
    }
    let after_open = &template[open + 1..];
    let closing_brace = after_open.find('}').map(|value| open + 1 + value);
    let replace_end = closing_brace.map_or(template.len(), |value| value + 1);
    let fragment_end = caret.min(closing_brace.unwrap_or(template.len()));
    let fragment = &template[open + 1..fragment_end];
    if fragment.contains(['{', '/', '\\']) {
        return None;
    }
    let suggestions = VARIABLE_IDS
        .into_iter()
        .filter(|id| id.starts_with(fragment))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if suggestions.is_empty() {
        return None;
    }
    Some(Completion {
        replace_start_utf16: byte_to_utf16(template, open),
        replace_end_utf16: byte_to_utf16(template, replace_end),
        suggestions,
    })
}

fn utf16_to_byte(text: &str, offset: usize) -> AppResult<usize> {
    if offset == 0 {
        return Ok(0);
    }
    let mut units = 0;
    for (byte, character) in text.char_indices() {
        if units == offset {
            return Ok(byte);
        }
        units += character.len_utf16();
        if units > offset {
            return Err(AppError::new("invalidUtf16Offset"));
        }
    }
    if units == offset {
        Ok(text.len())
    } else {
        Err(AppError::new("invalidUtf16Offset"))
    }
}

fn byte_to_utf16(text: &str, byte: usize) -> usize {
    text[..byte].encode_utf16().count()
}

fn issue(code: &str, variable: Option<String>) -> FilenameIssue {
    FilenameIssue {
        code: code.into(),
        variable_id: variable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn data() -> RecordingNameData {
        RecordingNameData {
            job_id: Uuid::parse_str("3b4e09c1-4cf7-4a2a-a8de-d8dbf0825e34").unwrap(),
            started_at: parse_recording_time("2026-12-31T14:30:25+02:00").unwrap(),
            language: "en".into(),
        }
    }

    #[test]
    fn renders_default_template() {
        assert_eq!(
            render("{date}_{time}_{language}", &data()).unwrap(),
            "2026-12-31_143025_en"
        );
    }

    #[test]
    fn completes_after_supplementary_character() {
        let result = inspect("🎤_{da}_notes", 6, &data()).unwrap();
        let completion = result.completion.unwrap();
        assert_eq!(completion.replace_start_utf16, 3);
        assert_eq!(completion.replace_end_utf16, 7);
        assert_eq!(completion.suggestions, ["date", "datetime"]);
        assert!(matches!(
            result.issues.first(),
            Some(FilenameIssue { variable_id: Some(id), .. }) if id == "da"
        ));
    }

    #[test]
    fn rejects_split_surrogate() {
        assert!(inspect("🎤_{date}", 1, &data()).is_err());
    }

    #[test]
    fn portable_validation_rejects_reserved_names() {
        assert!(validate_rendered("CON.txt").is_err());
        assert!(validate_rendered("lpt1").is_err());
        assert!(validate_rendered("report.").is_err());
        assert!(validate_rendered("../report").is_err());
    }

    proptest! {
        #[test]
        fn random_valid_utf16_offsets_never_panic(text in ".*", caret in 0usize..32) {
            let _ = inspect(&text, caret, &data());
        }
    }
}
