//! Files that go out with a message, in the shape each provider wants. What a provider cannot take is an error, never left out.
use crate::llm::Wire;
use anyhow::{Result, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

const MAX_TEXT: usize = 512 * 1024;
const MAX_MEDIA: usize = 20 * 1024 * 1024;

/// One file as a content part of a user message for this provider.
pub(crate) fn part(provider: &str, wire: Wire, name: &str, bytes: &[u8]) -> Result<Value> {
    let mime = match name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "gif" => "image/gif", "webp" => "image/webp",
        "pdf" => "application/pdf", "wav" => "audio/wav", "mp3" => "audio/mpeg", _ => "",
    };
    let (most, shown) = if mime.is_empty() { (MAX_TEXT, "512 KB for text") } else { (MAX_MEDIA, "20 MB for images, PDF and audio") };
    if bytes.is_empty() { bail!("cannot attach {name}: the file is empty"); }
    if mime.is_empty() {
        let Ok(text) = std::str::from_utf8(bytes) else { bail!("cannot attach {name}: only text, PNG, JPEG, GIF, WebP, PDF, WAV and MP3 files are supported") };
        if bytes.len() > most { bail!("cannot attach {name}: the limit is {shown}"); }
        return Ok(text_part(wire, &format!("Attached file {name}:\n{text}")));
    }
    if bytes.len() > most { bail!("cannot attach {name}: the limit is {shown}"); }
    let (pdf, audio) = (mime == "application/pdf", mime.starts_with("audio/"));
    let no = |what: &str| bail!("cannot attach {name}: {what} files are not supported with {provider}");
    let url = || format!("data:{mime};base64,{}", STANDARD.encode(bytes));
    Ok(match wire {
        Wire::Anthropic if audio => return no("audio"),
        Wire::Anthropic => json!({ "type": if pdf { "document" } else { "image" }, "source": { "type": "base64", "media_type": mime, "data": STANDARD.encode(bytes) } }),
        Wire::Gemini if mime == "image/gif" && provider == "vertex" => return no("GIF"),
        Wire::Gemini => json!({ "inlineData": { "mimeType": mime, "data": STANDARD.encode(bytes) } }),
        Wire::Responses if pdf => json!({ "type": "input_file", "filename": name, "file_data": url() }),
        Wire::Responses if audio => json!({ "type": "input_audio", "audio_url": url() }),
        Wire::Responses => json!({ "type": "input_image", "detail": "auto", "image_url": url() }),
        Wire::OpenAi if pdf => match provider {
            "openai" | "openrouter" | "vercel" => json!({ "type": "file", "file": { "filename": name, "file_data": url() } }),
            "mistral" => json!({ "type": "document_url", "document_url": url() }),
            _ => return no("PDF"),
        },
        Wire::OpenAi if audio => match provider {
            "openai" | "openrouter" | "llamacpp" => json!({ "type": "input_audio", "input_audio": { "data": STANDARD.encode(bytes), "format": if mime == "audio/wav" { "wav" } else { "mp3" } } }),
            _ => return no("audio"),
        },
        Wire::OpenAi => json!({ "type": "image_url", "image_url": { "url": url() } }),
    })
}
pub(crate) fn text_part(wire: Wire, text: &str) -> Value {
    match wire {
        Wire::Anthropic | Wire::OpenAi => json!({ "type": "text", "text": text }),
        Wire::Responses => json!({ "type": "input_text", "text": text }),
        Wire::Gemini => json!({ "text": text }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_provider_gets_its_own_shape_or_an_error() {
        let p = |who, wire, name: &str| part(who, wire, name, b"abc").map_err(|e| e.to_string());
        assert_eq!(p("anthropic", Wire::Anthropic, "a.PDF").unwrap(), json!({ "type": "document", "source": { "type": "base64", "media_type": "application/pdf", "data": "YWJj" } }));
        assert_eq!(p("openai", Wire::Responses, "a.pdf").unwrap(), json!({ "type": "input_file", "filename": "a.pdf", "file_data": "data:application/pdf;base64,YWJj" }));
        assert_eq!(p("gemini", Wire::Gemini, "a.jpg").unwrap(), json!({ "inlineData": { "mimeType": "image/jpeg", "data": "YWJj" } }));
        assert_eq!(p("mistral", Wire::OpenAi, "a.pdf").unwrap()["document_url"], "data:application/pdf;base64,YWJj");
        assert_eq!(p("ollama", Wire::OpenAi, "a.pdf").unwrap_err(), "cannot attach a.pdf: PDF files are not supported with ollama");
        assert_eq!(p("anthropic", Wire::Anthropic, "a.mp3").unwrap_err(), "cannot attach a.mp3: audio files are not supported with anthropic");
        assert_eq!(p("gemini", Wire::Gemini, "notes").unwrap(), json!({ "text": "Attached file notes:\nabc" }));
        assert!(part("gemini", Wire::Gemini, "x.dat", &[255, 254]).unwrap_err().to_string().contains("only text"));
        assert!(part("gemini", Wire::Gemini, "x.png", &[]).unwrap_err().to_string().contains("empty"));
    }
}
