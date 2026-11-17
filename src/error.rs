//! Error types, ported from core/error.py.
//!
//! Every error carries the four fields the two API surfaces need:
//! `error_code` / `api_error_code` / `extra_data` / `status`.
//! The Python subclasses only differ in defaults, so here we keep the
//! variant names and reproduce their defaults in constructors.

use std::collections::HashMap;

pub type ArcResult<T> = Result<T, ArcError>;

#[derive(Debug, Clone)]
pub struct ArcError {
    pub message: Option<String>,
    pub error_code: i32,
    pub api_error_code: i32,
    pub extra_data: Option<serde_json::Value>,
    pub status: u16,
    /// true for unexpected errors (sqlx/io): the transaction is rolled back,
    /// mirroring Python `Connect.__exit__` (ArcError commits, others roll back).
    pub rollback_tx: bool,
}

impl std::fmt::Display for ArcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.message {
            Some(m) => write!(f, "{:?}", m), // repr()-like
            None => write!(f, "None"),
        }
    }
}

impl std::error::Error for ArcError {}

impl ArcError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: Some(message.into()),
            error_code: 108,
            api_error_code: -999,
            extra_data: None,
            status: 200,
            rollback_tx: false,
        }
    }

    pub fn with_code(mut self, error_code: i32) -> Self {
        self.error_code = error_code;
        self
    }

    pub fn api(mut self, api_error_code: i32) -> Self {
        self.api_error_code = api_error_code;
        self
    }

    pub fn status(mut self, status: u16) -> Self {
        self.status = status;
        self
    }

    pub fn extra(mut self, extra: serde_json::Value) -> Self {
        self.extra_data = Some(extra);
        self
    }

    // ---- Sub-class constructors replicating core/error.py defaults ----

    /// InputError: error_code=108, api=-100
    pub fn input(message: impl Into<String>) -> Self {
        Self::new(message).api(-100)
    }

    /// DataExist: error_code=108, api=-4
    pub fn data_exist(message: impl Into<String>) -> Self {
        Self::new(message).api(-4)
    }

    /// NoData: error_code=108, api=-2
    pub fn no_data(message: impl Into<String>) -> Self {
        Self::new(message).api(-2)
    }

    /// PostError: error_code=108, api=-100
    pub fn post(message: impl Into<String>) -> Self {
        Self::new(message).api(-100)
    }

    /// UserBan: error_code=121, api=-202
    pub fn user_ban(message: impl Into<String>) -> Self {
        Self::new(message).with_code(121).api(-202)
    }

    /// ItemNotEnough: error_code=-6, api=-999
    pub fn item_not_enough(message: impl Into<String>) -> Self {
        Self::new(message).with_code(-6)
    }

    /// ItemUnavailable: error_code=-6, api=-999
    pub fn item_unavailable(message: impl Into<String>) -> Self {
        Self::new(message).with_code(-6)
    }

    /// RedeemUnavailable: error_code=505, api=-999
    pub fn redeem_unavailable(message: impl Into<String>) -> Self {
        Self::new(message).with_code(505)
    }

    /// MapLocked: error_code=108, api=-999
    pub fn map_locked(message: impl Into<String>) -> Self {
        Self::new(message)
    }

    /// StaminaNotEnough: error_code=107, api=-999
    pub fn stamina_not_enough(message: impl Into<String>) -> Self {
        Self::new(message).with_code(107)
    }

    /// TicketNotEnough: error_code=-6, api=-999
    pub fn ticket_not_enough(message: impl Into<String>) -> Self {
        Self::new(message).with_code(-6)
    }

    /// FriendError: error_code=108, api=-999
    pub fn friend_error(message: impl Into<String>) -> Self {
        Self::new(message)
    }

    /// NoAccess: error_code=108, api=-999, status=403
    pub fn no_access(message: impl Into<String>) -> Self {
        Self::new(message).status(403)
    }

    /// LowVersion: error_code=5, api=-999, status=403
    pub fn low_version(message: impl Into<String>) -> Self {
        Self::new(message).with_code(5).status(403)
    }

    /// Timeout: inherits ArcError defaults (108/-999/200)
    pub fn timeout(message: impl Into<String>) -> Self {
        Self::new(message)
    }

    /// RateLimit: error_code=108, api=-999, status=429
    pub fn rate_limit(message: impl Into<String>) -> Self {
        Self::new(message).status(429)
    }

    /// ConfigError: error_code=108, api=-999, status=500
    pub fn config_error(message: impl Into<String>) -> Self {
        Self::new(message).status(500)
    }
}

impl From<sqlx::Error> for ArcError {
    fn from(e: sqlx::Error) -> Self {
        log::error!("database error: {e}");
        let mut err = Self::new(format!("Database error: {e}")).status(500);
        err.rollback_tx = true;
        err
    }
}

impl From<serde_json::Error> for ArcError {
    fn from(e: serde_json::Error) -> Self {
        ArcError::input(format!("json error: {e}"))
    }
}

impl From<std::io::Error> for ArcError {
    fn from(e: std::io::Error) -> Self {
        let mut err = ArcError::new(format!("io error: {e}")).status(500);
        err.rollback_tx = true;
        err
    }
}

pub const UNKNOWN_ERROR_MESSAGE: &str = "Unknown Error";

/// CODE_MSG table from api/api_code.py.
pub fn api_code_msg(code: i32) -> &'static str {
    match code {
        0 => "",
        -1 => "See status code",
        -2 => "No data",
        -3 => "No data or user",
        -4 => "Data exist",
        -100 => "Invalid post data",
        -101 => "Invalid data type",
        -102 => "Invalid query parameter",
        -103 => "Invalid sort parameter",
        -104 => "Invalid sort order parameter",
        -105 => "Invalid URL parameter",
        -110 => "Invalid user_id",
        -120 => "Invalid item type",
        -121 => "No such item",
        -122 => "Item already exists",
        -123 => "The collection already has this item",
        -124 => "The collection does not have this item",
        -130 => "No such character",
        -131 => "Invalid skill ID",
        -200 => "No permission",
        -201 => "Wrong username or password",
        -202 => "User is banned",
        -203 => "Too many login attempts",
        -210 => "Username exists",
        -211 => "Email address exists",
        -212 => "User code exists",
        -213 => "Too many register attempts",
        _ => "Unknown error",
    }
}

/// Helper used by admin api error responses: if message is None use CODE_MSG.
pub fn api_error_message(e: &ArcError) -> String {
    match &e.message {
        Some(m) => m.clone(),
        None => api_code_msg(e.api_error_code).to_string(),
    }
}

pub type CodeMsgMap = HashMap<i32, &'static str>;
