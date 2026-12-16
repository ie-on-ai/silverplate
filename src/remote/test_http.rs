//! An in-memory transport for the remote module's unit tests.

use std::cell::RefCell;

use serde_json::Value;

use super::gitlab::{Http, Response};

type Reply = Result<Response, String>;

/// Replies by the first matching url suffix; records every url. A one-shot
/// reply set with `on_nth` takes precedence for the request it names.
pub(crate) struct FakeHttp {
    replies: RefCell<Vec<(String, Reply)>>,
    /// (url substring, which matching request (1-based), reply)
    nth: RefCell<Vec<(String, usize, Reply)>>,
    pub(crate) urls: RefCell<Vec<String>>,
    pub(crate) posted: RefCell<Vec<Value>>,
}

pub(crate) fn ok(body: &str) -> Reply {
    status(200, body)
}

pub(crate) fn status(code: u16, body: &str) -> Reply {
    Ok(Response {
        status: code,
        body: body.as_bytes().to_vec(),
    })
}

fn owned(replies: Vec<(&str, Reply)>) -> Vec<(String, Reply)> {
    replies
        .into_iter()
        .map(|(s, r)| (s.to_string(), r))
        .collect()
}

impl FakeHttp {
    pub(crate) fn new(replies: Vec<(&str, Reply)>) -> FakeHttp {
        FakeHttp::from_owned(owned(replies))
    }

    pub(crate) fn from_owned(replies: Vec<(String, Reply)>) -> FakeHttp {
        FakeHttp {
            replies: RefCell::new(replies),
            nth: RefCell::new(Vec::new()),
            urls: RefCell::new(Vec::new()),
            posted: RefCell::new(Vec::new()),
        }
    }

    /// Replaces every reply (the server changed).
    pub(crate) fn set(&self, replies: Vec<(String, Reply)>) {
        *self.replies.borrow_mut() = replies;
    }

    /// From now on, the `n`th request whose url contains `part` gets `reply`.
    pub(crate) fn on_nth(&self, part: &str, n: usize, reply: Reply) {
        let seen = self.count(part);
        self.nth
            .borrow_mut()
            .push((part.to_string(), seen + n, reply));
    }

    /// How many requests so far had `part` in their url.
    pub(crate) fn count(&self, part: &str) -> usize {
        self.urls
            .borrow()
            .iter()
            .filter(|u| u.contains(part))
            .count()
    }

    /// How many requests so far.
    pub(crate) fn requests(&self) -> usize {
        self.urls.borrow().len()
    }

    fn reply(&self, url: &str) -> Reply {
        self.urls.borrow_mut().push(url.to_string());
        for (part, at, r) in self.nth.borrow().iter() {
            if url.contains(part.as_str()) && self.count(part) == *at {
                return r.clone();
            }
        }
        for (suffix, r) in self.replies.borrow().iter() {
            if url.ends_with(suffix.as_str()) {
                return r.clone();
            }
        }
        Err("no reply".into())
    }
}

impl Http for &FakeHttp {
    fn get(&self, url: &str) -> Result<Response, String> {
        self.reply(url)
    }
    fn post_json(&self, url: &str, body: &Value) -> Result<Response, String> {
        self.posted.borrow_mut().push(body.clone());
        self.reply(url)
    }
}
