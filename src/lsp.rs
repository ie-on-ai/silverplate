//! The editor server: `silverplate lsp`.
//!
//! Lists reload on every check, so a changed word list shows on the next
//! keystroke. A list or check error is shown to the user and nothing is
//! published, so a failure never looks like a clean document.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use lsp_server::{Connection, ErrorCode, Message, Notification, Request, Response};
use lsp_types::notification::{
    DidChangeTextDocument, DidCloseTextDocument, DidOpenTextDocument, DidSaveTextDocument, Exit,
    LogMessage, Notification as _, PublishDiagnostics, ShowMessage,
};
use lsp_types::{
    Diagnostic, DiagnosticSeverity, InitializeResult, LogMessageParams, MessageType,
    NumberOrString, Position, PublishDiagnosticsParams, Range, ServerCapabilities,
    ShowMessageParams, TextDocumentSyncCapability, TextDocumentSyncKind, TextDocumentSyncOptions,
    TextDocumentSyncSaveOptions, Uri,
};
use silverplate_core::{check, Finding, Format, Severity};

use crate::lists::{find_project_root, resolve_language, ListOptions};
use crate::paths::suffix;
use crate::record::{self, CheckInput, Via};

type BoxError = Box<dyn std::error::Error + Send + Sync>;

pub(crate) fn run(folders: crate::folders::Folders) -> Result<(), BoxError> {
    let (connection, io_threads) = Connection::stdio();
    let capabilities = ServerCapabilities {
        text_document_sync: Some(TextDocumentSyncCapability::Options(
            TextDocumentSyncOptions {
                open_close: Some(true),
                change: Some(TextDocumentSyncKind::FULL),
                save: Some(TextDocumentSyncSaveOptions::SaveOptions(
                    lsp_types::SaveOptions {
                        include_text: Some(false),
                    },
                )),
                ..Default::default()
            },
        )),
        ..Default::default()
    };
    let (id, params) = connection.initialize_start()?;
    let require_project = params
        .get("initializationOptions")
        .and_then(|o| o.get("requireProject"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let result = InitializeResult {
        capabilities,
        server_info: None,
    };
    connection.initialize_finish(id, serde_json::to_value(result)?)?;

    // One thread handles every request, so the shared GitLab check never waits
    // on another caller; keep it so. GitLab is asked at most every 5 seconds.
    crate::remote::set_recheck_ok(std::time::Duration::from_secs(5));
    let mut server = Server::new(&connection, folders, require_project);
    let mut exit_before_shutdown = false;
    // Looked at before each message until the writer has been told once.
    let program = crate::upgrade::Program::current();
    let mut told = false;
    for message in &connection.receiver {
        let is_exit = matches!(&message, Message::Notification(n) if n.method == Exit::METHOD);
        if !told && !is_exit && program.replacement().is_some() {
            told = true;
            server.updated()?;
        }
        match message {
            Message::Request(req) => {
                if connection.handle_shutdown(&req)? {
                    break;
                }
                server.refuse(req)?;
            }
            Message::Notification(note) if note.method == Exit::METHOD => {
                exit_before_shutdown = true;
                break;
            }
            Message::Notification(note) => server.notify(note)?,
            Message::Response(_) => {}
        }
    }
    drop(server);
    drop(connection);
    io_threads.join()?;
    if exit_before_shutdown {
        // The protocol asks for exit code 1 here.
        return Err("exit before shutdown".into());
    }
    Ok(())
}

struct Server<'a> {
    connection: &'a Connection,
    /// Where the word lists, and the writer's own rows and packs, are read from.
    folders: crate::folders::Folders,
    state_dir: PathBuf,
    documents: HashMap<Uri, String>,
    shown: HashSet<String>,
    /// Only check documents inside a folder that opted in (set by the editor).
    require_project: bool,
}

impl<'a> Server<'a> {
    fn new(
        connection: &'a Connection,
        folders: crate::folders::Folders,
        require_project: bool,
    ) -> Server<'a> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let xdg_state = std::env::var("XDG_STATE_HOME").ok();
        Server {
            connection,
            folders,
            state_dir: record::state_dir_from(xdg_state.as_deref(), &home),
            documents: HashMap::new(),
            shown: HashSet::new(),
            require_project,
        }
    }

    fn send(&self, message: impl Into<Message>) -> Result<(), BoxError> {
        self.connection.sender.send(message.into())?;
        Ok(())
    }

    /// Tell the writer, once, that a new silverplate is installed; this one keeps serving.
    fn updated(&self) -> Result<(), BoxError> {
        let params = ShowMessageParams {
            typ: MessageType::INFO,
            message: "silverplate was updated; restart silverplate in your editor to use the new version."
                .to_string(),
        };
        self.send(Notification::new(ShowMessage::METHOD.to_string(), params))
    }

    fn refuse(&self, req: Request) -> Result<(), BoxError> {
        let reply = Response::new_err(
            req.id,
            ErrorCode::MethodNotFound as i32,
            format!("unsupported request: {}", req.method),
        );
        self.send(reply)
    }

    fn notify(&mut self, note: Notification) -> Result<(), BoxError> {
        match note.method.as_str() {
            DidOpenTextDocument::METHOD => {
                let Some(p) = self.params::<lsp_types::DidOpenTextDocumentParams>(note)? else {
                    return Ok(());
                };
                let uri = p.text_document.uri;
                self.documents.insert(uri.clone(), p.text_document.text);
                self.check_and_publish(&uri, true)
            }
            DidChangeTextDocument::METHOD => {
                let Some(p) = self.params::<lsp_types::DidChangeTextDocumentParams>(note)? else {
                    return Ok(());
                };
                let uri = p.text_document.uri;
                if let Some(change) = p.content_changes.into_iter().last() {
                    self.documents.insert(uri.clone(), change.text);
                }
                // A change is a keystroke: it is checked, never recorded.
                self.check_and_publish(&uri, false)
            }
            DidSaveTextDocument::METHOD => {
                let Some(p) = self.params::<lsp_types::DidSaveTextDocumentParams>(note)? else {
                    return Ok(());
                };
                self.check_and_publish(&p.text_document.uri, true)
            }
            DidCloseTextDocument::METHOD => {
                let Some(p) = self.params::<lsp_types::DidCloseTextDocumentParams>(note)? else {
                    return Ok(());
                };
                self.documents.remove(&p.text_document.uri);
                self.clear_errors(&p.text_document.uri);
                self.publish(p.text_document.uri, Vec::new())
            }
            _ => Ok(()),
        }
    }

    /// The notification's parameters. A malformed one is logged to the editor and
    /// skipped, so one bad message never ends the server.
    fn params<T: serde::de::DeserializeOwned>(
        &self,
        note: Notification,
    ) -> Result<Option<T>, BoxError> {
        match serde_json::from_value(note.params) {
            Ok(p) => Ok(Some(p)),
            Err(e) => {
                self.send(Notification::new(
                    LogMessage::METHOD.to_string(),
                    LogMessageParams {
                        typ: MessageType::ERROR,
                        message: format!("silverplate: ignored a malformed {}: {e}", note.method),
                    },
                ))?;
                Ok(None)
            }
        }
    }

    /// Forget the errors already shown for one document, so a repeat is shown again.
    fn clear_errors(&mut self, uri: &Uri) {
        let prefix = format!("error:{}:", uri.as_str());
        self.shown.retain(|m| !m.starts_with(&prefix));
    }

    /// Check one document and publish the result. A `record` check (an open or a save)
    /// is also written to the record.
    fn check_and_publish(&mut self, uri: &Uri, record: bool) -> Result<(), BoxError> {
        let Some(text) = self.documents.get(uri).cloned() else {
            return Ok(());
        };
        let path = file_path(uri);
        let project_dir = path
            .as_deref()
            .and_then(Path::parent)
            .and_then(find_project_root);
        if self.require_project && project_dir.is_none() {
            return self.publish(uri.clone(), Vec::new());
        }
        let format = path
            .as_deref()
            .map(|p| Format::from_suffix(&suffix(&p.to_string_lossy())))
            .unwrap_or(Format::Markdown);
        // The HTML reader splits lines on `\n` only. `\r` and `\n` are one byte each,
        // so spans still fit the original text.
        let checked = if format == Format::Html {
            text.replace('\r', "\n")
        } else {
            text.clone()
        };
        let language = match resolve_language(None, project_dir.as_deref(), &checked, format) {
            Ok(language) => language,
            Err(e) => return self.show_error(uri, e.to_string()),
        };
        let loaded = match self.folders.load(ListOptions {
            config_dir: PathBuf::new(), // set by `Folders::load`
            project_dir,
            default_packs: true,
            extra_terms: Vec::new(),
            reader: None,
            packs: Vec::new(),
            language: Some(language),
            personal_dir: Some(self.folders.personal_dir()),
        }) {
            Ok(loaded) => loaded,
            Err(e) => return self.show_error(uri, e.to_string()),
        };
        for warning in &loaded.warnings {
            if self.shown.insert(format!("log:{warning}")) {
                self.send(Notification::new(
                    LogMessage::METHOD.to_string(),
                    LogMessageParams {
                        typ: MessageType::WARNING,
                        message: warning.clone(),
                    },
                ))?;
            }
        }
        match check(&checked, format, &loaded.terms) {
            Ok(findings) => {
                // A recovery re-arms this document's error, so a repeat failure is shown again.
                self.clear_errors(uri);
                if record && record::enabled() {
                    if let Some(path) = path.as_deref() {
                        let input = CheckInput {
                            via: Via::Lsp,
                            doc: Some(record::doc_key_for_path(path)),
                            text: &checked,
                            format,
                            loaded: &loaded,
                            findings: &findings,
                            model: None,
                        };
                        // The record never changes the diagnostics; a failure is logged once.
                        if let Err(e) = record::record_check(&self.state_dir, &input) {
                            let message = format!("silverplate: record: {e}");
                            if self.shown.insert(format!("log:{message}")) {
                                self.send(Notification::new(
                                    LogMessage::METHOD.to_string(),
                                    LogMessageParams {
                                        typ: MessageType::WARNING,
                                        message,
                                    },
                                ))?;
                            }
                        }
                    }
                }
                self.publish(uri.clone(), to_diagnostics(&text, &findings))
            }
            Err(e) => self.show_error(uri, e.0),
        }
    }

    fn show_error(&mut self, uri: &Uri, message: String) -> Result<(), BoxError> {
        if !self
            .shown
            .insert(format!("error:{}:{message}", uri.as_str()))
        {
            return Ok(());
        }
        self.send(Notification::new(
            ShowMessage::METHOD.to_string(),
            ShowMessageParams {
                typ: MessageType::ERROR,
                message,
            },
        ))
    }

    fn publish(&self, uri: Uri, diagnostics: Vec<Diagnostic>) -> Result<(), BoxError> {
        self.send(Notification::new(
            PublishDiagnostics::METHOD.to_string(),
            PublishDiagnosticsParams::new(uri, diagnostics, None),
        ))
    }
}

/// The file behind a `file:` URI; anything else has no path.
fn file_path(uri: &Uri) -> Option<PathBuf> {
    url::Url::parse(uri.as_str()).ok()?.to_file_path().ok()
}

/// Byte offsets where each line starts. LSP lines end at `\n`, `\r\n` or `\r`.
struct LineIndex {
    starts: Vec<usize>,
}

impl LineIndex {
    fn new(text: &str) -> LineIndex {
        let bytes = text.as_bytes();
        let mut starts = vec![0];
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\r' if bytes.get(i + 1) == Some(&b'\n') => {
                    i += 1;
                    starts.push(i + 1);
                }
                b'\r' | b'\n' => starts.push(i + 1),
                _ => {}
            }
            i += 1;
        }
        LineIndex { starts }
    }

    /// Line and UTF-16 column of `byte`, which must lie on a char boundary of `text`.
    fn position(&self, text: &str, byte: usize) -> Position {
        let line = self.starts.partition_point(|&s| s <= byte) - 1;
        let column = text[self.starts[line]..byte].encode_utf16().count();
        Position::new(line as u32, column as u32)
    }
}

fn to_diagnostics(text: &str, findings: &[Finding]) -> Vec<Diagnostic> {
    let index = LineIndex::new(text);
    findings
        .iter()
        .filter_map(|f| {
            let span = f.span.as_ref()?;
            let mut message = format!("{}: {}", f.kind.as_str(), f.term);
            if !f.gloss.is_empty() {
                message.push_str(" \u{2192} ");
                message.push_str(&f.gloss);
            }
            if !f.source.is_empty() {
                message.push_str("\nfrom: ");
                message.push_str(&f.source);
            }
            Some(Diagnostic {
                range: Range::new(
                    index.position(text, span.start),
                    index.position(text, span.end),
                ),
                severity: Some(match f.severity {
                    Severity::Warning => DiagnosticSeverity::WARNING,
                    Severity::Information => DiagnosticSeverity::INFORMATION,
                }),
                code: Some(NumberOrString::String(f.kind.as_str().to_string())),
                source: Some("silverplate".to_string()),
                message,
                ..Default::default()
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use silverplate_core::{Kind, Where};

    #[test]
    fn line_index_counts_utf16_and_all_line_ends() {
        let t = "😀 플릿";
        assert_eq!(LineIndex::new(t).position(t, 5), Position::new(0, 3));
        let t = "a\r\nb";
        assert_eq!(LineIndex::new(t).position(t, 3), Position::new(1, 0));
        let t = "a\rb";
        assert_eq!(LineIndex::new(t).position(t, 2), Position::new(1, 0));
    }

    #[test]
    fn diagnostics_carry_kind_severity_and_provenance() {
        let text = "플릿";
        let f = Finding {
            rule: "jargon",
            kind: Kind::Replace,
            term: "플릿".into(),
            gloss: "전장비".into(),
            source: "review 2026-01".into(),
            severity: Severity::Warning,
            location: Where::Line(1),
            span: Some(0..6),
            repeat: false,
        };
        let d = to_diagnostics(text, &[f]);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].message, "replace: 플릿 → 전장비\nfrom: review 2026-01");
        assert_eq!(
            d[0].code,
            Some(lsp_types::NumberOrString::String("replace".into()))
        );
        assert_eq!(d[0].severity, Some(lsp_types::DiagnosticSeverity::WARNING));
        assert_eq!(d[0].source.as_deref(), Some("silverplate"));
        assert_eq!(d[0].range.end, Position::new(0, 2));
    }
}
