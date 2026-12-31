//! Runtime SQLite loader implementing [`OpenCodeDbSource`] without bundled `rusqlite` (ADR-004).
//!
//! - On Windows: dynamically loads `System32\winsqlite3.dll` using
//!   `LoadLibraryExW(..., LOAD_LIBRARY_SEARCH_SYSTEM32)`, opens read-only URIs with
//!   `busy_timeout = 200` and `PRAGMA query_only = ON`, and reads raw JSON `data` TEXT
//!   rows (zero SQL `json_extract()`).
//! - On non-Windows targets: provides a safe unavailable stub so zero extra crates are needed.

use std::path::{Path, PathBuf};

use notchi_agents::{OpenCodeDbSource, RawDbMessage, StorageError};

/// Read-only OpenCode SQLite reader backed by system `winsqlite3.dll` on Windows.
pub struct SystemSqliteDb {
    #[cfg_attr(not(windows), allow(dead_code))]
    db_path: PathBuf,
    #[cfg(windows)]
    api: Option<imp::WinSqliteApi>,
}

impl SystemSqliteDb {
    /// Opens a handle configuration targeting `db_path`.
    ///
    /// Lazily probes `winsqlite3.dll` on Windows; gracefully becomes unavailable if the
    /// DLL or database file is missing.
    #[must_use]
    pub fn open(db_path: PathBuf) -> Self {
        #[cfg(windows)]
        let api = if db_path.is_file() {
            imp::WinSqliteApi::load()
        } else {
            None
        };
        Self {
            db_path,
            #[cfg(windows)]
            api,
        }
    }

    /// Returns the configured database path.
    #[allow(dead_code)]
    #[must_use]
    pub fn db_path(&self) -> &Path {
        &self.db_path
    }
}

impl OpenCodeDbSource for SystemSqliteDb {
    fn is_available(&self) -> bool {
        #[cfg(windows)]
        {
            self.api.is_some() && self.db_path.is_file()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    fn has_v2_schema(&self) -> bool {
        #[cfg(windows)]
        {
            let Some(ref api) = self.api else {
                return false;
            };
            if !self.db_path.is_file() {
                return false;
            }
            api.has_table(&self.db_path, "session_v2")
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    fn has_v1_schema(&self) -> bool {
        #[cfg(windows)]
        {
            let Some(ref api) = self.api else {
                return false;
            };
            if !self.db_path.is_file() {
                return false;
            }
            api.has_table(&self.db_path, "session")
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    fn read_v2_messages(&self, since_ms: u64) -> Result<Vec<RawDbMessage>, StorageError> {
        #[cfg(windows)]
        {
            let api = self
                .api
                .as_ref()
                .ok_or_else(|| StorageError::Unavailable("winsqlite3.dll not loaded".to_owned()))?;
            if !self.db_path.is_file() {
                return Err(StorageError::Unavailable(format!(
                    "database file missing: {}",
                    self.db_path.display()
                )));
            }
            api.query_messages(&self.db_path, true, since_ms)
        }
        #[cfg(not(windows))]
        {
            let _ = since_ms;
            Err(StorageError::Unavailable(
                "system winsqlite3.dll loader is only available on Windows".to_owned(),
            ))
        }
    }

    fn read_v1_messages(&self, since_ms: u64) -> Result<Vec<RawDbMessage>, StorageError> {
        #[cfg(windows)]
        {
            let api = self
                .api
                .as_ref()
                .ok_or_else(|| StorageError::Unavailable("winsqlite3.dll not loaded".to_owned()))?;
            if !self.db_path.is_file() {
                return Err(StorageError::Unavailable(format!(
                    "database file missing: {}",
                    self.db_path.display()
                )));
            }
            api.query_messages(&self.db_path, false, since_ms)
        }
        #[cfg(not(windows))]
        {
            let _ = since_ms;
            Err(StorageError::Unavailable(
                "system winsqlite3.dll loader is only available on Windows".to_owned(),
            ))
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::{c_char, c_int, c_void, CString};
    use std::path::Path;
    use std::ptr;
    use std::slice;

    use super::to_sqlite_ro_uri;
    use notchi_agents::{RawDbMessage, StorageError};
    use windows::core::{s, w};
    use windows::Win32::Foundation::{FreeLibrary, HMODULE};
    use windows::Win32::System::LibraryLoader::{
        GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
    };

    const SQLITE_OK: c_int = 0;
    const SQLITE_ROW: c_int = 100;
    const SQLITE_DONE: c_int = 101;
    const SQLITE_OPEN_READONLY: c_int = 0x0000_0001;
    const SQLITE_OPEN_URI: c_int = 0x0000_0040;
    const BUSY_TIMEOUT_MS: c_int = 200;

    type Sqlite3OpenV2 = unsafe extern "C" fn(
        filename: *const c_char,
        pp_db: *mut *mut c_void,
        flags: c_int,
        z_vfs: *const c_char,
    ) -> c_int;
    type Sqlite3CloseV2 = unsafe extern "C" fn(db: *mut c_void) -> c_int;
    type Sqlite3BusyTimeout = unsafe extern "C" fn(db: *mut c_void, ms: c_int) -> c_int;
    type Sqlite3PrepareV2 = unsafe extern "C" fn(
        db: *mut c_void,
        z_sql: *const c_char,
        n_byte: c_int,
        pp_stmt: *mut *mut c_void,
        pz_tail: *mut *const c_char,
    ) -> c_int;
    type Sqlite3BindInt64 =
        unsafe extern "C" fn(stmt: *mut c_void, index: c_int, value: i64) -> c_int;
    type Sqlite3Step = unsafe extern "C" fn(stmt: *mut c_void) -> c_int;
    type Sqlite3ColumnText = unsafe extern "C" fn(stmt: *mut c_void, col: c_int) -> *const u8;
    type Sqlite3ColumnBytes = unsafe extern "C" fn(stmt: *mut c_void, col: c_int) -> c_int;
    type Sqlite3ColumnInt64 = unsafe extern "C" fn(stmt: *mut c_void, col: c_int) -> i64;
    type Sqlite3Finalize = unsafe extern "C" fn(stmt: *mut c_void) -> c_int;

    pub struct WinSqliteApi {
        module: HMODULE,
        open_v2: Sqlite3OpenV2,
        close_v2: Sqlite3CloseV2,
        busy_timeout: Sqlite3BusyTimeout,
        prepare_v2: Sqlite3PrepareV2,
        bind_int64: Sqlite3BindInt64,
        step: Sqlite3Step,
        column_text: Sqlite3ColumnText,
        column_bytes: Sqlite3ColumnBytes,
        column_int64: Sqlite3ColumnInt64,
        finalize: Sqlite3Finalize,
    }

    // SAFETY: `WinSqliteApi` holds only an immutable `HMODULE` reference and C function pointers
    // loaded from `System32\winsqlite3.dll`; each call opens and closes its own DB connection.
    unsafe impl Send for WinSqliteApi {}
    // SAFETY: See `Send` impl above.
    unsafe impl Sync for WinSqliteApi {}

    impl Drop for WinSqliteApi {
        fn drop(&mut self) {
            if !self.module.is_invalid() {
                // SAFETY: `self.module` was returned by `LoadLibraryExW` and is freed once in Drop.
                let _ = unsafe { FreeLibrary(self.module) };
            }
        }
    }

    struct DbGuard<'a> {
        api: &'a WinSqliteApi,
        db: *mut c_void,
    }

    impl Drop for DbGuard<'_> {
        fn drop(&mut self) {
            if !self.db.is_null() {
                // SAFETY: `self.db` was opened by `sqlite3_open_v2` and is closed once here.
                let _ = unsafe { (self.api.close_v2)(self.db) };
            }
        }
    }

    struct StmtGuard<'a> {
        api: &'a WinSqliteApi,
        stmt: *mut c_void,
    }

    impl Drop for StmtGuard<'_> {
        fn drop(&mut self) {
            if !self.stmt.is_null() {
                // SAFETY: `self.stmt` was prepared by `sqlite3_prepare_v2` and is finalized once here.
                let _ = unsafe { (self.api.finalize)(self.stmt) };
            }
        }
    }

    impl WinSqliteApi {
        pub fn load() -> Option<Self> {
            // SAFETY: Loads `winsqlite3.dll` strictly from System32 to block DLL planting.
            let module =
                unsafe { LoadLibraryExW(w!("winsqlite3.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
                    .ok()?;
            // SAFETY: Each symbol name is a valid static NUL-terminated ASCII string and
            // matches the documented SQLite C ABI signatures in `winsqlite3.dll`.
            unsafe {
                let Some(open_v2) = GetProcAddress(module, s!("sqlite3_open_v2")) else {
                    let _ = FreeLibrary(module);
                    return None;
                };
                let Some(close_v2) = GetProcAddress(module, s!("sqlite3_close_v2")) else {
                    let _ = FreeLibrary(module);
                    return None;
                };
                let Some(busy_timeout) = GetProcAddress(module, s!("sqlite3_busy_timeout")) else {
                    let _ = FreeLibrary(module);
                    return None;
                };
                let Some(prepare_v2) = GetProcAddress(module, s!("sqlite3_prepare_v2")) else {
                    let _ = FreeLibrary(module);
                    return None;
                };
                let Some(bind_int64) = GetProcAddress(module, s!("sqlite3_bind_int64")) else {
                    let _ = FreeLibrary(module);
                    return None;
                };
                let Some(step) = GetProcAddress(module, s!("sqlite3_step")) else {
                    let _ = FreeLibrary(module);
                    return None;
                };
                let Some(column_text) = GetProcAddress(module, s!("sqlite3_column_text")) else {
                    let _ = FreeLibrary(module);
                    return None;
                };
                let Some(column_bytes) = GetProcAddress(module, s!("sqlite3_column_bytes")) else {
                    let _ = FreeLibrary(module);
                    return None;
                };
                let Some(column_int64) = GetProcAddress(module, s!("sqlite3_column_int64")) else {
                    let _ = FreeLibrary(module);
                    return None;
                };
                let Some(finalize) = GetProcAddress(module, s!("sqlite3_finalize")) else {
                    let _ = FreeLibrary(module);
                    return None;
                };
                Some(Self {
                    module,
                    open_v2: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        Sqlite3OpenV2,
                    >(open_v2),
                    close_v2: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        Sqlite3CloseV2,
                    >(close_v2),
                    busy_timeout: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        Sqlite3BusyTimeout,
                    >(busy_timeout),
                    prepare_v2: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        Sqlite3PrepareV2,
                    >(prepare_v2),
                    bind_int64: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        Sqlite3BindInt64,
                    >(bind_int64),
                    step: std::mem::transmute::<unsafe extern "system" fn() -> isize, Sqlite3Step>(
                        step,
                    ),
                    column_text: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        Sqlite3ColumnText,
                    >(column_text),
                    column_bytes: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        Sqlite3ColumnBytes,
                    >(column_bytes),
                    column_int64: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        Sqlite3ColumnInt64,
                    >(column_int64),
                    finalize: std::mem::transmute::<
                        unsafe extern "system" fn() -> isize,
                        Sqlite3Finalize,
                    >(finalize),
                })
            }
        }

        fn open_readonly(&self, db_path: &Path) -> Result<DbGuard<'_>, StorageError> {
            let uri = to_sqlite_ro_uri(db_path);
            let c_uri = CString::new(uri)
                .map_err(|_| StorageError::Unavailable("invalid SQLite URI path".to_owned()))?;
            let mut db: *mut c_void = ptr::null_mut();
            // SAFETY: `c_uri` is NUL-terminated UTF-8 and `db` is a valid out-pointer.
            let rc = unsafe {
                (self.open_v2)(
                    c_uri.as_ptr(),
                    &mut db,
                    SQLITE_OPEN_READONLY | SQLITE_OPEN_URI,
                    ptr::null(),
                )
            };
            let guard = DbGuard { api: self, db };
            if rc != SQLITE_OK || guard.db.is_null() {
                return Err(StorageError::Unavailable(format!(
                    "sqlite3_open_v2 failed with rc={rc}"
                )));
            }
            // SAFETY: `guard.db` is a valid open SQLite handle.
            let bt_rc = unsafe { (self.busy_timeout)(guard.db, BUSY_TIMEOUT_MS) };
            if bt_rc != SQLITE_OK {
                return Err(StorageError::QueryFailed(format!(
                    "sqlite3_busy_timeout failed rc={bt_rc}"
                )));
            }
            // Enforce read-only query mode defensively in addition to SQLITE_OPEN_READONLY.
            self.exec_noop(guard.db, "PRAGMA query_only = ON;")?;
            Ok(guard)
        }

        fn exec_noop(&self, db: *mut c_void, sql: &str) -> Result<(), StorageError> {
            let c_sql = CString::new(sql)
                .map_err(|_| StorageError::QueryFailed("invalid SQL string".to_owned()))?;
            let mut stmt: *mut c_void = ptr::null_mut();
            // SAFETY: `db` and `c_sql` are valid; `stmt` receives the prepared statement.
            let rc =
                unsafe { (self.prepare_v2)(db, c_sql.as_ptr(), -1, &mut stmt, ptr::null_mut()) };
            if rc != SQLITE_OK || stmt.is_null() {
                return Err(StorageError::QueryFailed(format!(
                    "sqlite3_prepare_v2 failed rc={rc}"
                )));
            }
            let guard = StmtGuard { api: self, stmt };
            // SAFETY: `guard.stmt` is valid and finalized on Drop.
            let step_rc = unsafe { (self.step)(guard.stmt) };
            if step_rc != SQLITE_DONE && step_rc != SQLITE_ROW {
                return Err(StorageError::QueryFailed(format!(
                    "sqlite3_step failed for '{sql}' rc={step_rc}"
                )));
            }
            Ok(())
        }

        pub fn has_table(&self, db_path: &Path, table_name: &str) -> bool {
            let Ok(db) = self.open_readonly(db_path) else {
                return false;
            };
            let sql = match table_name {
                "session_v2" => {
                    "SELECT 1 FROM sqlite_master WHERE type='table' AND name='session_v2' LIMIT 1"
                }
                "session" => {
                    "SELECT 1 FROM sqlite_master WHERE type='table' AND name='session' LIMIT 1"
                }
                _ => return false,
            };
            let Ok(c_sql) = CString::new(sql) else {
                return false;
            };
            let mut stmt: *mut c_void = ptr::null_mut();
            // SAFETY: `db.db` and static `c_sql` are valid.
            let rc =
                unsafe { (self.prepare_v2)(db.db, c_sql.as_ptr(), -1, &mut stmt, ptr::null_mut()) };
            if rc != SQLITE_OK || stmt.is_null() {
                return false;
            }
            let guard = StmtGuard { api: self, stmt };
            // SAFETY: `guard.stmt` is valid and finalized on Drop.
            unsafe { (self.step)(guard.stmt) == SQLITE_ROW }
        }

        pub fn query_messages(
            &self,
            db_path: &Path,
            v2: bool,
            since_ms: u64,
        ) -> Result<Vec<RawDbMessage>, StorageError> {
            let db = self.open_readonly(db_path)?;
            let sql = if v2 {
                "SELECT id, session_id, type, time_created, data FROM session_message WHERE time_updated > ?1 ORDER BY time_updated ASC LIMIT 2000"
            } else {
                "SELECT id, session_id, NULL, time_created, data FROM message WHERE time_updated > ?1 ORDER BY time_updated ASC LIMIT 2000"
            };
            let c_sql = CString::new(sql)
                .map_err(|_| StorageError::QueryFailed("invalid SQL query".to_owned()))?;
            let mut stmt: *mut c_void = ptr::null_mut();
            // SAFETY: `db.db` and `c_sql` are valid.
            let rc =
                unsafe { (self.prepare_v2)(db.db, c_sql.as_ptr(), -1, &mut stmt, ptr::null_mut()) };
            if rc != SQLITE_OK || stmt.is_null() {
                return Err(StorageError::QueryFailed(format!(
                    "sqlite3_prepare_v2 failed rc={rc}"
                )));
            }
            let guard = StmtGuard { api: self, stmt };
            let since_i64 = i64::try_from(since_ms).unwrap_or(i64::MAX);
            // SAFETY: `guard.stmt` has 1 parameter placeholder `?1`.
            let bind_rc = unsafe { (self.bind_int64)(guard.stmt, 1, since_i64) };
            if bind_rc != SQLITE_OK {
                return Err(StorageError::QueryFailed(format!(
                    "sqlite3_bind_int64 failed rc={bind_rc}"
                )));
            }

            let mut rows = Vec::new();
            loop {
                // SAFETY: `guard.stmt` is valid and owned by this scope.
                let step_rc = unsafe { (self.step)(guard.stmt) };
                if step_rc == SQLITE_DONE {
                    break;
                }
                if step_rc != SQLITE_ROW {
                    return Err(StorageError::QueryFailed(format!(
                        "sqlite3_step failed rc={step_rc}"
                    )));
                }
                let id = self.read_text_col(guard.stmt, 0).unwrap_or_default();
                let session_id = self.read_text_col(guard.stmt, 1);
                let row_type = self.read_text_col(guard.stmt, 2);
                // SAFETY: Column 3 exists on both SELECT statements.
                let time_created_raw = unsafe { (self.column_int64)(guard.stmt, 3) };
                let time_created_ms = u64::try_from(time_created_raw.max(0)).unwrap_or(0);
                let Some(data_json) = self.read_text_col(guard.stmt, 4) else {
                    continue;
                };
                rows.push(RawDbMessage {
                    id,
                    session_id,
                    row_type,
                    time_created_ms,
                    data_json,
                });
            }
            Ok(rows)
        }

        fn read_text_col(&self, stmt: *mut c_void, col: c_int) -> Option<String> {
            // SAFETY: Caller passes an in-bounds column index after `SQLITE_ROW`.
            let ptr = unsafe { (self.column_text)(stmt, col) };
            if ptr.is_null() {
                return None;
            }
            // SAFETY: Reading byte length right after `sqlite3_column_text` is valid until next step.
            let len = unsafe { (self.column_bytes)(stmt, col) };
            if len <= 0 {
                return Some(String::new());
            }
            let byte_len = usize::try_from(len).ok()?;
            // SAFETY: SQLite guarantees `ptr` points to at least `byte_len` valid bytes.
            let bytes = unsafe { slice::from_raw_parts(ptr, byte_len) };
            Some(String::from_utf8_lossy(bytes).into_owned())
        }
    }
}

#[cfg(any(windows, test))]
fn percent_encode_uri_path(input: &str, out: &mut String) {
    for b in input.bytes() {
        match b {
            b'%' => out.push_str("%25"),
            b'?' => out.push_str("%3F"),
            b'#' => out.push_str("%23"),
            b' ' => out.push_str("%20"),
            0x21..=0x7E => out.push(b as char),
            _ => {
                use std::fmt::Write as _;
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
}

#[cfg(any(windows, test))]
fn to_sqlite_ro_uri(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let mut encoded = String::with_capacity(raw.len() + 24);
    // Normalize Windows extended-length prefixes (`\\?\`, `\\?\UNC\`) and UNC shares (`\\host\share`).
    if let Some(rest) = raw
        .strip_prefix("//?/UNC/")
        .or_else(|| raw.strip_prefix("//?/unc/"))
    {
        encoded.push_str("file://");
        percent_encode_uri_path(rest.trim_start_matches('/'), &mut encoded);
    } else if let Some(rest) = raw.strip_prefix("//?/") {
        encoded.push_str("file:///");
        percent_encode_uri_path(rest.trim_start_matches('/'), &mut encoded);
    } else if let Some(rest) = raw.strip_prefix("//") {
        encoded.push_str("file://");
        percent_encode_uri_path(rest.trim_start_matches('/'), &mut encoded);
    } else {
        encoded.push_str("file:///");
        percent_encode_uri_path(raw.trim_start_matches('/'), &mut encoded);
    }
    encoded.push_str("?mode=ro");
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_windows_stub_reports_unavailable() {
        let db = SystemSqliteDb::open(PathBuf::from("/nonexistent/opencode.db"));
        #[cfg(not(windows))]
        {
            assert!(!db.is_available());
            assert!(!db.has_v2_schema());
            assert!(!db.has_v1_schema());
            assert!(db.read_v2_messages(0).is_err());
            assert!(db.read_v1_messages(0).is_err());
        }
        assert_eq!(db.db_path(), Path::new("/nonexistent/opencode.db"));
    }

    #[test]
    fn sqlite_ro_uri_normalizes_extended_and_unc_paths() {
        assert_eq!(
            to_sqlite_ro_uri(Path::new(r"C:\Users\Me\my db#1%.sqlite")),
            "file:///C:/Users/Me/my%20db%231%25.sqlite?mode=ro"
        );
        assert_eq!(
            to_sqlite_ro_uri(Path::new(r"\\?\C:\Users\Me\opencode.db")),
            "file:///C:/Users/Me/opencode.db?mode=ro"
        );
        assert_eq!(
            to_sqlite_ro_uri(Path::new(r"\\?\UNC\server\share\opencode.db")),
            "file://server/share/opencode.db?mode=ro"
        );
        assert_eq!(
            to_sqlite_ro_uri(Path::new(r"\\server\share\dir\opencode.db")),
            "file://server/share/dir/opencode.db?mode=ro"
        );
        assert_eq!(
            to_sqlite_ro_uri(Path::new("/tmp/opencode.db")),
            "file:///tmp/opencode.db?mode=ro"
        );
    }
}
