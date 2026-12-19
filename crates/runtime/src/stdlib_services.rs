//! Native services backing Guion' durable-state and interoperability APIs.
use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use rusqlite::{
    params_from_iter,
    types::{Value as SqliteValue, ValueRef},
    Connection, OpenFlags,
};

pub use guion_vm_core::services::*;
/// The busy deadline, in milliseconds, that every SQLite operation of a command-line or embedded
/// program waits for a lock before failing: `sqlite_begin` fails with `E_SQLITE_BEGIN` once a
/// single attempt has waited this long. It applies per attempt, and a program cannot change it
/// (`PRAGMA` is rejected). `language/host-api.md` quotes this number and a test compares them.
pub const SQLITE_BUSY_DEADLINE_MS: u64 = 2_000;

/// The largest deadline an embedder may configure for a registry.
const SQLITE_BUSY_DEADLINE_CEILING_MS: u64 = 30_000;
const CLOSED_HANDLE_CACHE: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalDateTime {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    pub microsecond: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemporalResolution {
    pub kind: &'static str,
    pub local: LocalDateTime,
    pub timezone: String,
    pub unix_microseconds: Vec<i64>,
}

pub fn resolve_local_time(
    local: LocalDateTime,
    timezone: &str,
) -> Result<TemporalResolution, ServiceError> {
    let as_int = |value: i64, code: &str, field: &str| {
        i32::try_from(value).map_err(|_| {
            ServiceError::new(
                code,
                format!("{field} is outside the supported integer range"),
            )
        })
    };
    let year = as_int(local.year, "E_DATE", "year")?;
    let month = as_int(local.month, "E_DATE", "month")?;
    let day = as_int(local.day, "E_DATE", "day")?;
    let hour = as_int(local.hour, "E_TIME", "hour")?;
    let minute = as_int(local.minute, "E_TIME", "minute")?;
    let second = as_int(local.second, "E_TIME", "second")?;
    let microsecond = as_int(local.microsecond, "E_TIME", "microsecond")?;
    if timezone.contains('\0') {
        return Err(ServiceError::new(
            "E_TIMEZONE_UNKNOWN",
            "time zone identifier contains a NUL byte",
        ));
    }
    let zone = guion_tz::zone_for_tzid(timezone).ok_or_else(|| {
        ServiceError::new(
            "E_TIMEZONE_UNKNOWN",
            "time zone identifier is not present in Guion's packaged data",
        )
    })?;
    let resolution = resolve_in_zone(zone, [year, month, day, hour, minute, second, microsecond])?;
    let count = resolution.len();
    let mut unix_microseconds = Vec::with_capacity(count);
    for seconds in resolution {
        let micros = seconds
            .checked_mul(1_000_000)
            .and_then(|value| value.checked_add(local.microsecond))
            .ok_or_else(|| {
                ServiceError::new(
                    "E_TIME_RANGE",
                    "resolved instant is outside the supported microsecond range",
                )
            })?;
        unix_microseconds.push(micros);
    }
    Ok(TemporalResolution {
        kind: resolution_kind(count),
        local,
        timezone: timezone.to_owned(),
        unix_microseconds,
    })
}

fn resolution_kind(count: usize) -> &'static str {
    match count {
        0 => "gap",
        1 => "exact",
        _ => "fold",
    }
}

fn is_leap_year(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// Checks a local date and clock reading (years 1 through 2582) and returns every instant, in Unix
/// seconds and ascending, at which the zone's clock reads it.
fn resolve_in_zone(zone: guion_tz::Zone, fields: [i32; 7]) -> Result<Vec<i64>, ServiceError> {
    let [year, month, day, hour, minute, second, microsecond] = fields;
    if !(1..=2582).contains(&year) || !(1..=12).contains(&month) {
        return Err(ServiceError::new(
            "E_DATE",
            "date is outside the supported Gregorian range (years 1 through 2582)",
        ));
    }
    const MONTH_LENGTHS: [i32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let max_day = MONTH_LENGTHS[(month - 1) as usize] + i32::from(month == 2 && is_leap_year(year));
    if day < 1 || day > max_day {
        return Err(ServiceError::new(
            "E_DATE",
            "day is not valid for the supplied Gregorian month and year",
        ));
    }
    if !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=59).contains(&second)
        || !(0..=999_999).contains(&microsecond)
    {
        return Err(ServiceError::new(
            "E_TIME",
            "clock fields are outside their supported ranges",
        ));
    }
    match zone.resolve_local(
        i64::from(year),
        month as u8,
        day as u8,
        hour as u8,
        minute as u8,
        second as u8,
    ) {
        guion_tz::Resolution::Exact(t) => Ok(vec![t]),
        guion_tz::Resolution::Gap => Ok(Vec::new()),
        guion_tz::Resolution::Fold(first, second) => Ok(vec![first, second]),
        guion_tz::Resolution::Complex => Err(ServiceError::new(
            "E_TIMEZONE_COMPLEX",
            "local time has more than two valid timezone interpretations",
        )),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SqlValue {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct SqlRow {
    pub columns: Vec<String>,
    pub values: Vec<SqlValue>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DbHandle {
    owner: u64,
    id: u64,
}

impl DbHandle {
    pub fn from_parts(owner: u64, id: u64) -> Self {
        Self { owner, id }
    }
    pub fn parts(self) -> (u64, u64) {
        (self.owner, self.id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TransactionHandle {
    owner: u64,
    id: u64,
}

impl TransactionHandle {
    pub fn from_parts(owner: u64, id: u64) -> Self {
        Self { owner, id }
    }
    pub fn parts(self) -> (u64, u64) {
        (self.owner, self.id)
    }
}

#[derive(Debug)]
struct DatabaseResource {
    connection: Connection,
    active_transaction: Option<u64>,
}

#[derive(Debug)]
struct TransactionResource {
    database_id: u64,
    cancellation: std::sync::Arc<AtomicBool>,
    read_only: bool,
}

/// Owns SQLite connections and transactions for one runtime instance.
#[derive(Debug)]
pub struct DatabaseRegistry {
    owner: u64,
    next_id: u64,
    databases: HashMap<u64, DatabaseResource>,
    transactions: HashMap<u64, TransactionResource>,
    allowed_roots: Vec<PathBuf>,
    max_result_bytes: usize,
    max_rows: usize,
    busy_deadline: Duration,
    closed_databases: HashSet<u64>,
    closed_transactions: HashSet<u64>,
}

impl DatabaseRegistry {
    pub fn new(max_result_bytes: usize, max_rows: usize, busy_deadline_ms: u64) -> Self {
        Self::with_roots(
            Vec::<PathBuf>::new(),
            max_result_bytes,
            max_rows,
            busy_deadline_ms,
        )
    }

    pub fn with_roots(
        roots: impl IntoIterator<Item = PathBuf>,
        max_result_bytes: usize,
        max_rows: usize,
        busy_deadline_ms: u64,
    ) -> Self {
        let allowed_roots = roots
            .into_iter()
            .filter_map(|root| root.canonicalize().ok())
            .collect();
        Self {
            owner: guion_vm_core::services::next_service_owner(),
            next_id: 1,
            databases: HashMap::new(),
            transactions: HashMap::new(),
            allowed_roots,
            max_result_bytes,
            max_rows,
            busy_deadline: Duration::from_millis(
                busy_deadline_ms.clamp(1, SQLITE_BUSY_DEADLINE_CEILING_MS),
            ),
            closed_databases: HashSet::new(),
            closed_transactions: HashSet::new(),
        }
    }

    pub fn open(&mut self, path: impl AsRef<Path>) -> Result<DbHandle, ServiceError> {
        let path = self.resolve_database_path(path.as_ref())?;
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE;
        let connection = Connection::open_with_flags(&path, flags).map_err(|error| {
            sqlite_error("E_SQLITE_OPEN", error).at_path(path.to_string_lossy())
        })?;
        connection
            .busy_timeout(self.busy_deadline)
            .map_err(|error| sqlite_error("E_SQLITE_OPEN", error))?;
        connection
            .pragma_update(None, "trusted_schema", false)
            .map_err(|error| sqlite_error("E_SQLITE_OPEN", error))?;
        let id = self.allocate_id()?;
        self.databases.insert(
            id,
            DatabaseResource {
                connection,
                active_transaction: None,
            },
        );
        Ok(DbHandle {
            owner: self.owner,
            id,
        })
    }

    fn resolve_database_path(&self, path: &Path) -> Result<PathBuf, ServiceError> {
        if path.as_os_str().is_empty() || !path.is_absolute() {
            return Err(ServiceError::new(
                "E_SQLITE_PATH",
                "database path must be an absolute path inside a granted root",
            ));
        }
        if path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
        {
            return Err(ServiceError::new(
                "E_SQLITE_PATH",
                "database path may not contain parent-directory traversal",
            ));
        }
        let parent = path.parent().ok_or_else(|| {
            ServiceError::new("E_SQLITE_PATH", "database path has no parent directory")
        })?;
        let canonical_parent = parent.canonicalize().map_err(|error| {
            ServiceError::new(
                "E_SQLITE_PATH",
                format!("database directory is unavailable: {error}"),
            )
        })?;
        let candidate =
            canonical_parent.join(path.file_name().ok_or_else(|| {
                ServiceError::new("E_SQLITE_PATH", "database path has no filename")
            })?);
        let resolved = if candidate.exists() {
            candidate.canonicalize().map_err(|error| {
                ServiceError::new(
                    "E_SQLITE_PATH",
                    format!("database path is unavailable: {error}"),
                )
            })?
        } else {
            candidate
        };
        if !self
            .allowed_roots
            .iter()
            .any(|root| resolved.starts_with(root))
        {
            return Err(ServiceError::new(
                "E_SQLITE_PATH",
                "database path is outside every granted root",
            ));
        }
        Ok(resolved)
    }

    /// Opens a write transaction (`BEGIN IMMEDIATE`): it takes the write lock at once, so
    /// writers serialize and a reader that uses it waits for them.
    pub fn begin(&mut self, database: DbHandle) -> Result<TransactionHandle, ServiceError> {
        self.begin_with_mode(database, false)
    }

    /// Opens a read transaction (`BEGIN DEFERRED`): it takes no write lock, so it does not wait
    /// for a writer to start; a statement that would write is `E_SQLITE_READ_ONLY`.
    pub fn begin_read(&mut self, database: DbHandle) -> Result<TransactionHandle, ServiceError> {
        self.begin_with_mode(database, true)
    }

    fn begin_with_mode(
        &mut self,
        database: DbHandle,
        read_only: bool,
    ) -> Result<TransactionHandle, ServiceError> {
        self.check_db_owner(database)?;
        if !self.databases.contains_key(&database.id) {
            return Err(self.database_closed_error(database.id));
        }
        if self
            .databases
            .get(&database.id)
            .is_some_and(|resource| resource.active_transaction.is_some())
        {
            return Err(ServiceError::new(
                "E_SQLITE_NESTED_TRANSACTION",
                "nested SQLite transactions are not allowed",
            ));
        }
        let id = self.allocate_id()?;
        let resource = match self.databases.get_mut(&database.id) {
            Some(resource) => resource,
            None => {
                return Err(ServiceError::new(
                    "E_RESOURCE_STALE",
                    "database handle is stale",
                ));
            }
        };
        resource
            .connection
            .execute_batch(if read_only {
                "BEGIN DEFERRED"
            } else {
                "BEGIN IMMEDIATE"
            })
            .map_err(|error| sqlite_error("E_SQLITE_BEGIN", error))?;
        resource.active_transaction = Some(id);
        self.transactions.insert(
            id,
            TransactionResource {
                database_id: database.id,
                cancellation: Default::default(),
                read_only,
            },
        );
        Ok(TransactionHandle {
            owner: self.owner,
            id,
        })
    }

    pub fn set_cancelled(
        &mut self,
        transaction: TransactionHandle,
        cancelled: std::sync::Arc<AtomicBool>,
    ) -> Result<(), ServiceError> {
        let resource = self.transaction_mut(transaction)?;
        resource.cancellation = cancelled;
        Ok(())
    }

    pub fn execute(
        &mut self,
        transaction: TransactionHandle,
        sql: &str,
        values: &[SqlValue],
    ) -> Result<i64, ServiceError> {
        let (database_id, cancellation) = self.transaction_snapshot(transaction)?;
        validate_sql(sql)?;
        let read_only = self.transaction_is_read_only(transaction);
        let deadline = Instant::now() + self.busy_deadline;
        let resource = self
            .databases
            .get_mut(&database_id)
            .ok_or_else(|| ServiceError::new("E_SQLITE_STALE", "database handle is stale"))?;
        if read_only {
            ensure_read_only_statement(&resource.connection, sql)?;
        }
        install_progress_handler(&resource.connection, cancellation.clone(), deadline);
        let params = values.iter().map(sqlite_owned_value).collect::<Vec<_>>();
        let result = resource
            .connection
            .execute(sql, params_from_iter(params.iter()))
            .map(|count| i64::try_from(count).unwrap_or(i64::MAX))
            .map_err(|error| {
                sqlite_error(
                    if cancellation.load(Ordering::Acquire) {
                        "E_SQLITE_CANCELLED"
                    } else {
                        "E_SQLITE_EXECUTE"
                    },
                    error,
                )
            });
        clear_progress_handler(&resource.connection);
        result
    }

    pub fn query(
        &mut self,
        transaction: TransactionHandle,
        sql: &str,
        values: &[SqlValue],
    ) -> Result<Vec<SqlRow>, ServiceError> {
        let (database_id, cancellation) = self.transaction_snapshot(transaction)?;
        validate_sql(sql)?;
        let read_only = self.transaction_is_read_only(transaction);
        let deadline = Instant::now() + self.busy_deadline;
        let max_rows = self.max_rows;
        let max_bytes = self.max_result_bytes;
        let resource = self
            .databases
            .get_mut(&database_id)
            .ok_or_else(|| ServiceError::new("E_SQLITE_STALE", "database handle is stale"))?;
        if read_only {
            ensure_read_only_statement(&resource.connection, sql)?;
        }
        install_progress_handler(&resource.connection, cancellation.clone(), deadline);
        let params = values.iter().map(sqlite_owned_value).collect::<Vec<_>>();
        let result = (|| {
            let mut statement = resource
                .connection
                .prepare(sql)
                .map_err(|error| sqlite_error("E_SQLITE_QUERY", error))?;
            let columns = statement
                .column_names()
                .iter()
                .map(|name| (*name).to_owned())
                .collect::<Vec<_>>();
            let mut rows = statement
                .query(params_from_iter(params.iter()))
                .map_err(|error| sqlite_error("E_SQLITE_QUERY", error))?;
            let mut output = Vec::new();
            let mut used_bytes = columns.iter().map(String::len).sum::<usize>();
            while let Some(row) = rows
                .next()
                .map_err(|error| sqlite_error("E_SQLITE_QUERY", error))?
            {
                if cancellation.load(Ordering::Acquire) {
                    return Err(ServiceError::new(
                        "E_SQLITE_CANCELLED",
                        "SQLite query was cancelled",
                    ));
                }
                if output.len() >= max_rows {
                    return Err(ServiceError::new(
                        "E_SQLITE_RESULT_LIMIT",
                        "SQLite query exceeded the configured row limit",
                    ));
                }
                let mut values = Vec::with_capacity(columns.len());
                for index in 0..columns.len() {
                    let value = match row
                        .get_ref(index)
                        .map_err(|error| sqlite_error("E_SQLITE_QUERY", error))?
                    {
                        ValueRef::Null => SqlValue::Null,
                        ValueRef::Integer(value) => SqlValue::Integer(value),
                        ValueRef::Real(value) if value.is_finite() => SqlValue::Real(value),
                        ValueRef::Real(_) => {
                            return Err(ServiceError::new(
                                "E_SQLITE_VALUE",
                                "SQLite returned a non-finite real number",
                            ));
                        }
                        ValueRef::Text(bytes) => SqlValue::Text(
                            std::str::from_utf8(bytes)
                                .map_err(|_| {
                                    ServiceError::new(
                                        "E_SQLITE_UTF8",
                                        "SQLite returned invalid UTF-8 text",
                                    )
                                })?
                                .to_owned(),
                        ),
                        ValueRef::Blob(bytes) => SqlValue::Blob(bytes.to_vec()),
                    };
                    used_bytes = used_bytes.saturating_add(sql_value_size(&value));
                    if used_bytes > max_bytes {
                        return Err(ServiceError::new(
                            "E_SQLITE_RESULT_LIMIT",
                            "SQLite query exceeded the configured result-byte limit",
                        ));
                    }
                    values.push(value);
                }
                output.push(SqlRow {
                    columns: columns.clone(),
                    values,
                });
            }
            Ok(output)
        })();
        clear_progress_handler(&resource.connection);
        result
    }

    /// Runs a query and returns each column as typed arrays instead of one record for every row
    /// (artifact format 115). A column holds integers (`i64`), integers and reals (`f64`) or
    /// text; NULL is a value that is not valid. A column that mixes text with numbers, holds a
    /// BLOB, holds only NULL, or has more distinct texts than `max_dictionary` is
    /// `E_SQLITE_COLUMNS`: the caller reads the rows with `query` instead.
    pub fn query_columns(
        &mut self,
        transaction: TransactionHandle,
        sql: &str,
        values: &[SqlValue],
        max_dictionary: usize,
    ) -> Result<Vec<SqlColumnData>, ServiceError> {
        let (database_id, cancellation) = self.transaction_snapshot(transaction)?;
        validate_sql(sql)?;
        let read_only = self.transaction_is_read_only(transaction);
        let deadline = Instant::now() + self.busy_deadline;
        let max_rows = self.max_rows;
        let max_bytes = self.max_result_bytes;
        let resource = self
            .databases
            .get_mut(&database_id)
            .ok_or_else(|| ServiceError::new("E_SQLITE_STALE", "database handle is stale"))?;
        if read_only {
            ensure_read_only_statement(&resource.connection, sql)?;
        }
        install_progress_handler(&resource.connection, cancellation.clone(), deadline);
        let params = values.iter().map(sqlite_owned_value).collect::<Vec<_>>();
        let result = (|| {
            let mut statement = resource
                .connection
                .prepare(sql)
                .map_err(|error| sqlite_error("E_SQLITE_QUERY", error))?;
            let names = statement
                .column_names()
                .iter()
                .map(|name| (*name).to_owned())
                .collect::<Vec<_>>();
            let mut rows = statement
                .query(params_from_iter(params.iter()))
                .map_err(|error| sqlite_error("E_SQLITE_QUERY", error))?;
            let mut builders = names
                .iter()
                .map(|_| ColumnBuilder::default())
                .collect::<Vec<_>>();
            let mut count = 0usize;
            let mut used_bytes = names.iter().map(String::len).sum::<usize>();
            while let Some(row) = rows
                .next()
                .map_err(|error| sqlite_error("E_SQLITE_QUERY", error))?
            {
                if cancellation.load(Ordering::Acquire) {
                    return Err(ServiceError::new(
                        "E_SQLITE_CANCELLED",
                        "SQLite query was cancelled",
                    ));
                }
                if count >= max_rows {
                    return Err(ServiceError::new(
                        "E_SQLITE_RESULT_LIMIT",
                        "SQLite query exceeded the configured row limit",
                    ));
                }
                for (index, builder) in builders.iter_mut().enumerate() {
                    let value = row
                        .get_ref(index)
                        .map_err(|error| sqlite_error("E_SQLITE_QUERY", error))?;
                    used_bytes = used_bytes.saturating_add(builder.push(value, max_dictionary)?);
                }
                if used_bytes > max_bytes {
                    return Err(ServiceError::new(
                        "E_SQLITE_RESULT_LIMIT",
                        "SQLite query exceeded the configured result-byte limit",
                    ));
                }
                count += 1;
            }
            let mut columns = Vec::with_capacity(builders.len());
            for (name, builder) in names.into_iter().zip(builders) {
                columns.push(builder.finish(name)?);
            }
            Ok(columns)
        })();
        clear_progress_handler(&resource.connection);
        result
    }

    /// Inserts `rows` rows built from typed columns with multi-row statements: `prefix` (for
    /// example `INSERT INTO "t" ("a", "b") VALUES `) followed by `(?, ?)` groups, at most
    /// `per_statement` rows to a statement, every value bound. Returns the rows inserted.
    pub fn insert_columns(
        &mut self,
        transaction: TransactionHandle,
        prefix: &str,
        columns: &[SqlInsertColumn<'_>],
        rows: usize,
        per_statement: usize,
    ) -> Result<i64, ServiceError> {
        let (database_id, cancellation) = self.transaction_snapshot(transaction)?;
        validate_sql(prefix)?;
        if self.transaction_is_read_only(transaction) {
            return Err(ServiceError::new(
                "E_SQLITE_READ_ONLY",
                "a read transaction cannot insert",
            ));
        }
        let width = columns.len();
        if width == 0 || per_statement == 0 {
            return Err(ServiceError::new(
                "E_SQLITE_EXECUTE",
                "an insert needs at least one column and one row to a statement",
            ));
        }
        let resource = self
            .databases
            .get_mut(&database_id)
            .ok_or_else(|| ServiceError::new("E_SQLITE_STALE", "database handle is stale"))?;
        let mut inserted = 0i64;
        let mut start = 0usize;
        let group = format!("({})", vec!["?"; width].join(", "));
        while start < rows {
            if cancellation.load(Ordering::Acquire) {
                return Err(ServiceError::new(
                    "E_SQLITE_CANCELLED",
                    "SQLite insert was cancelled",
                ));
            }
            let stop = (start + per_statement).min(rows);
            let sql = format!("{prefix}{}", vec![group.as_str(); stop - start].join(", "));
            let deadline = Instant::now() + self.busy_deadline;
            install_progress_handler(&resource.connection, cancellation.clone(), deadline);
            let result = (|| {
                let mut statement = resource
                    .connection
                    .prepare_cached(&sql)
                    .map_err(|error| sqlite_error("E_SQLITE_EXECUTE", error))?;
                let mut params: Vec<rusqlite::types::ToSqlOutput<'_>> =
                    Vec::with_capacity((stop - start) * width);
                for row in start..stop {
                    for column in columns {
                        params.push(rusqlite::types::ToSqlOutput::Borrowed(column.value(row)));
                    }
                }
                statement
                    .execute(params_from_iter(params.iter()))
                    .map_err(|error| {
                        sqlite_error(
                            if cancellation.load(Ordering::Acquire) {
                                "E_SQLITE_CANCELLED"
                            } else {
                                "E_SQLITE_EXECUTE"
                            },
                            error,
                        )
                    })
            })();
            clear_progress_handler(&resource.connection);
            inserted += i64::try_from(result?).unwrap_or(i64::MAX);
            start = stop;
        }
        Ok(inserted)
    }

    pub fn commit(&mut self, transaction: TransactionHandle) -> Result<(), ServiceError> {
        self.finish_transaction(transaction, "COMMIT", "E_SQLITE_COMMIT")
    }

    pub fn rollback(&mut self, transaction: TransactionHandle) -> Result<(), ServiceError> {
        self.finish_transaction(transaction, "ROLLBACK", "E_SQLITE_ROLLBACK")
    }

    fn finish_transaction(
        &mut self,
        transaction: TransactionHandle,
        sql: &str,
        code: &str,
    ) -> Result<(), ServiceError> {
        self.check_tx_owner(transaction)?;
        let tx = self
            .transactions
            .get(&transaction.id)
            .ok_or_else(|| self.transaction_closed_error(transaction.id))?;
        let database_id = tx.database_id;
        let connection = &self
            .databases
            .get(&database_id)
            .ok_or_else(|| ServiceError::new("E_SQLITE_STALE", "database handle is stale"))?
            .connection;
        if !(sql == "ROLLBACK" && connection.is_autocommit()) {
            connection
                .execute_batch(sql)
                .map_err(|error| sqlite_error(code, error))?;
        }
        if let Some(database) = self.databases.get_mut(&database_id) {
            database.active_transaction = None;
        }
        self.transactions.remove(&transaction.id);
        remember_closed_handle(&mut self.closed_transactions, transaction.id, self.next_id);
        Ok(())
    }

    pub fn close(&mut self, database: DbHandle) -> Result<(), ServiceError> {
        self.check_db_owner(database)?;
        let mut resource = self
            .databases
            .remove(&database.id)
            .ok_or_else(|| self.database_closed_error(database.id))?;
        if let Some(tx_id) = resource.active_transaction.take() {
            let _ = resource.connection.execute_batch("ROLLBACK");
            self.transactions.remove(&tx_id);
            remember_closed_handle(&mut self.closed_transactions, tx_id, self.next_id);
        }
        remember_closed_handle(&mut self.closed_databases, database.id, self.next_id);
        Ok(())
    }

    pub fn close_all(&mut self) {
        let next_id = self.next_id;
        for (id, database) in std::mem::take(&mut self.databases) {
            if let Some(transaction_id) = database.active_transaction {
                let _ = database.connection.execute_batch("ROLLBACK");
                remember_closed_handle(&mut self.closed_transactions, transaction_id, next_id);
            }
            remember_closed_handle(&mut self.closed_databases, id, next_id);
        }
        for id in self.transactions.keys().copied().collect::<Vec<_>>() {
            remember_closed_handle(&mut self.closed_transactions, id, next_id);
        }
        self.transactions.clear();
    }

    pub fn open_count(&self) -> usize {
        self.databases.len()
    }
    pub fn transaction_count(&self) -> usize {
        self.transactions.len()
    }

    fn check_db_owner(&self, handle: DbHandle) -> Result<(), ServiceError> {
        if handle.owner != self.owner {
            return Err(ServiceError::new(
                "E_RESOURCE_OWNER",
                "database handle belongs to another runtime instance",
            ));
        }
        Ok(())
    }
    fn check_tx_owner(&self, handle: TransactionHandle) -> Result<(), ServiceError> {
        if handle.owner != self.owner {
            return Err(ServiceError::new(
                "E_RESOURCE_OWNER",
                "transaction handle belongs to another runtime instance",
            ));
        }
        Ok(())
    }
    fn transaction_mut(
        &mut self,
        handle: TransactionHandle,
    ) -> Result<&mut TransactionResource, ServiceError> {
        self.check_tx_owner(handle)?;
        if !self.transactions.contains_key(&handle.id) {
            return Err(self.transaction_closed_error(handle.id));
        }
        match self.transactions.get_mut(&handle.id) {
            Some(resource) => Ok(resource),
            None => Err(ServiceError::new(
                "E_RESOURCE_STALE",
                "transaction handle is stale",
            )),
        }
    }
    fn transaction_snapshot(
        &self,
        handle: TransactionHandle,
    ) -> Result<(u64, std::sync::Arc<AtomicBool>), ServiceError> {
        self.check_tx_owner(handle)?;
        self.transactions
            .get(&handle.id)
            .map(|tx| (tx.database_id, tx.cancellation.clone()))
            .ok_or_else(|| self.transaction_closed_error(handle.id))
    }
    fn transaction_is_read_only(&self, handle: TransactionHandle) -> bool {
        self.transactions
            .get(&handle.id)
            .is_some_and(|tx| tx.read_only)
    }
    fn database_closed_error(&self, id: u64) -> ServiceError {
        ServiceError::new(
            if self.closed_databases.contains(&id) {
                "E_RESOURCE_CLOSED"
            } else {
                "E_RESOURCE_STALE"
            },
            "database handle is closed or stale",
        )
    }
    fn transaction_closed_error(&self, id: u64) -> ServiceError {
        ServiceError::new(
            if self.closed_transactions.contains(&id) {
                "E_RESOURCE_CLOSED"
            } else {
                "E_RESOURCE_STALE"
            },
            "transaction handle is closed or stale",
        )
    }
    fn allocate_id(&mut self) -> Result<u64, ServiceError> {
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).ok_or_else(|| {
            ServiceError::new("E_RESOURCE_LIMIT", "native resource handle space exhausted")
        })?;
        Ok(id)
    }
}

fn remember_closed_handle(handles: &mut HashSet<u64>, id: u64, next_id: u64) {
    handles.insert(id);
    if handles.len() > CLOSED_HANDLE_CACHE {
        let oldest_kept = next_id.saturating_sub(CLOSED_HANDLE_CACHE as u64);
        handles.retain(|closed_id| *closed_id >= oldest_kept);
    }
}

impl Drop for DatabaseRegistry {
    fn drop(&mut self) {
        self.close_all();
    }
}

/// One column of a query read as typed arrays (see `DatabaseRegistry::query_columns`). Only the
/// storage for `kind` has the column's length; `valid` is true where the value is not NULL.
#[derive(Clone, Debug, PartialEq)]
pub struct SqlColumnData {
    pub name: String,
    /// `"i64"`, `"f64"` or `"text"`.
    pub kind: &'static str,
    pub ints: Vec<i64>,
    pub floats: Vec<f64>,
    pub codes: Vec<i64>,
    pub dictionary: Vec<String>,
    pub valid: Vec<bool>,
}

/// A column to insert: the storage of its kind, borrowed, and which rows hold a value.
pub struct SqlInsertColumn<'a> {
    pub kind: &'a str,
    pub ints: &'a [i64],
    pub floats: &'a [f64],
    pub flags: &'a [bool],
    pub codes: &'a [i64],
    pub dictionary: Vec<&'a str>,
    pub valid: &'a [bool],
}

impl<'a> SqlInsertColumn<'a> {
    fn value(&self, row: usize) -> ValueRef<'a> {
        if !self.valid[row] {
            return ValueRef::Null;
        }
        match self.kind {
            "i64" => ValueRef::Integer(self.ints[row]),
            "f64" => ValueRef::Real(self.floats[row]),
            "bool" => ValueRef::Integer(i64::from(self.flags[row])),
            _ => ValueRef::Text(self.dictionary[self.codes[row] as usize].as_bytes()),
        }
    }
}

#[derive(Default)]
struct ColumnBuilder {
    /// 0 nothing but NULL so far, 1 integers, 2 reals (and integers), 3 text, 4 anything else.
    state: u8,
    ints: Vec<i64>,
    floats: Vec<f64>,
    codes: Vec<i64>,
    dictionary: Vec<String>,
    lookup: HashMap<String, i64>,
    valid: Vec<bool>,
}

impl ColumnBuilder {
    /// Adds one value; returns the bytes it adds to the result.
    fn push(&mut self, value: ValueRef<'_>, max_dictionary: usize) -> Result<usize, ServiceError> {
        let rows = self.valid.len();
        match value {
            ValueRef::Null => {
                self.valid.push(false);
                match self.state {
                    1 => self.ints.push(0),
                    2 => self.floats.push(0.0),
                    3 => self.codes.push(0),
                    _ => {}
                }
                Ok(1)
            }
            ValueRef::Integer(number) => {
                match self.state {
                    0 => {
                        self.state = 1;
                        self.ints = vec![0; rows];
                        self.ints.push(number);
                    }
                    1 => self.ints.push(number),
                    2 => self.floats.push(number as f64),
                    _ => self.make_other(),
                }
                self.valid.push(true);
                Ok(8)
            }
            ValueRef::Real(number) => {
                if !number.is_finite() {
                    return Err(ServiceError::new(
                        "E_SQLITE_VALUE",
                        "SQLite returned a non-finite real number",
                    ));
                }
                match self.state {
                    0 => {
                        self.state = 2;
                        self.floats = vec![0.0; rows];
                        self.floats.push(number);
                    }
                    1 => {
                        self.state = 2;
                        self.floats = self.ints.iter().map(|value| *value as f64).collect();
                        self.ints = Vec::new();
                        self.floats.push(number);
                    }
                    2 => self.floats.push(number),
                    _ => self.make_other(),
                }
                self.valid.push(true);
                Ok(8)
            }
            ValueRef::Text(bytes) => {
                let text = std::str::from_utf8(bytes).map_err(|_| {
                    ServiceError::new("E_SQLITE_UTF8", "SQLite returned invalid UTF-8 text")
                })?;
                if self.state == 0 {
                    self.state = 3;
                    self.codes = vec![0; rows];
                }
                let mut added = 8;
                if self.state == 3 {
                    let code = match self.lookup.get(text) {
                        Some(code) => *code,
                        None => {
                            if self.dictionary.len() >= max_dictionary {
                                self.make_other();
                                self.valid.push(true);
                                return Ok(added);
                            }
                            let code = self.dictionary.len() as i64;
                            self.dictionary.push(text.to_owned());
                            self.lookup.insert(text.to_owned(), code);
                            added += text.len();
                            code
                        }
                    };
                    self.codes.push(code);
                } else {
                    self.make_other();
                }
                self.valid.push(true);
                Ok(added)
            }
            ValueRef::Blob(bytes) => {
                self.make_other();
                self.valid.push(true);
                Ok(bytes.len())
            }
        }
    }

    /// The column is something the typed arrays cannot hold: drop what was gathered.
    fn make_other(&mut self) {
        self.state = 4;
        self.ints = Vec::new();
        self.floats = Vec::new();
        self.codes = Vec::new();
        self.dictionary = Vec::new();
        self.lookup = HashMap::new();
    }

    fn finish(self, name: String) -> Result<SqlColumnData, ServiceError> {
        let kind = match self.state {
            1 => "i64",
            2 => "f64",
            3 => "text",
            _ => {
                return Err(ServiceError::new(
                    "E_SQLITE_COLUMNS",
                    format!(
                        "column `{name}` mixes text with numbers, holds a BLOB or holds only NULL, so it has no typed array"
                    ),
                ))
            }
        };
        Ok(SqlColumnData {
            name,
            kind,
            ints: self.ints,
            floats: self.floats,
            codes: self.codes,
            dictionary: self.dictionary,
            valid: self.valid,
        })
    }
}

fn install_progress_handler(
    connection: &Connection,
    cancellation: std::sync::Arc<AtomicBool>,
    deadline: Instant,
) {
    connection.progress_handler(
        1000,
        Some(move || cancellation.load(Ordering::Acquire) || Instant::now() >= deadline),
    );
}

fn clear_progress_handler(connection: &Connection) {
    connection.progress_handler(0, None::<fn() -> bool>);
}

fn sqlite_owned_value(value: &SqlValue) -> SqliteValue {
    match value {
        SqlValue::Null => SqliteValue::Null,
        SqlValue::Integer(value) => SqliteValue::Integer(*value),
        SqlValue::Real(value) => SqliteValue::Real(*value),
        SqlValue::Text(value) => SqliteValue::Text(value.clone()),
        SqlValue::Blob(value) => SqliteValue::Blob(value.clone()),
    }
}

fn sql_value_size(value: &SqlValue) -> usize {
    match value {
        SqlValue::Null => 1,
        SqlValue::Integer(_) | SqlValue::Real(_) => 8,
        SqlValue::Text(value) => value.len(),
        SqlValue::Blob(value) => value.len(),
    }
}

fn sqlite_error(code: &str, error: impl std::fmt::Display) -> ServiceError {
    ServiceError::new(code, error.to_string())
}

/// A read transaction accepts only statements SQLite itself reports as read-only, and no
/// statement that would end or nest the transaction behind the registry's back.
fn ensure_read_only_statement(connection: &Connection, sql: &str) -> Result<(), ServiceError> {
    let refused = || {
        ServiceError::new(
            "E_SQLITE_READ_ONLY",
            "a read transaction cannot run a statement that writes or changes the transaction",
        )
    };
    let tokens = sql_tokens(sql)?;
    if tokens.first().is_some_and(|token| {
        matches!(
            token.as_str(),
            "BEGIN" | "COMMIT" | "END" | "ROLLBACK" | "SAVEPOINT" | "RELEASE"
        )
    }) {
        return Err(refused());
    }
    // A statement that does not compile is reported by the operation itself.
    if let Ok(statement) = connection.prepare(sql) {
        if !statement.readonly() {
            return Err(refused());
        }
    }
    Ok(())
}

fn validate_sql(sql: &str) -> Result<(), ServiceError> {
    let tokens = sql_tokens(sql)?;
    for forbidden in ["ATTACH", "DETACH", "VACUUM", "PRAGMA", "LOAD_EXTENSION"] {
        if tokens.iter().any(|token| token == forbidden) {
            return Err(ServiceError::new(
                "E_SQLITE_POLICY",
                format!("{forbidden} is disabled by the database policy"),
            ));
        }
    }
    Ok(())
}

fn sql_tokens(sql: &str) -> Result<Vec<String>, ServiceError> {
    let bytes = sql.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\'' | b'"' | b'`' | b'[' => {
                let delimiter = if bytes[index] == b'[' {
                    b']'
                } else {
                    bytes[index]
                };
                index += 1;
                while index < bytes.len() {
                    if bytes[index] == delimiter {
                        if delimiter != b']' && bytes.get(index + 1) == Some(&delimiter) {
                            index += 2;
                            continue;
                        }
                        index += 1;
                        break;
                    }
                    index += 1;
                }
            }
            b'-' if bytes.get(index + 1) == Some(&b'-') => {
                index += 2;
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index += 2;
                while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/')
                {
                    index += 1;
                }
                if index + 1 >= bytes.len() {
                    return Err(ServiceError::new(
                        "E_SQLITE_SYNTAX",
                        "unterminated SQL comment",
                    ));
                }
                index += 2;
            }
            byte if byte.is_ascii_alphabetic() || byte == b'_' => {
                let start = index;
                index += 1;
                while index < bytes.len()
                    && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
                {
                    index += 1;
                }
                tokens.push(sql[start..index].to_ascii_uppercase());
            }
            _ => index += 1,
        }
    }
    Ok(tokens)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalendarEvent {
    pub uid: String,
    pub summary: String,
    pub start_resolution: Option<TemporalResolution>,
    pub end_resolution: Option<TemporalResolution>,
    pub start_date: Option<(i32, u8, u8)>,
    pub end_date: Option<(i32, u8, u8)>,
    pub status: String,
    pub all_day: bool,
    pub recurrence_rule: Option<String>,
}

/// Reads a calendar with Guion's own iCalendar reader (`guion-ical`).
pub fn calendar_parse(source: &str) -> Result<Vec<CalendarEvent>, ServiceError> {
    let events =
        guion_ical::parse(source).map_err(|error| ServiceError::new(error.code, error.message))?;
    let mut out = Vec::with_capacity(events.len());
    for event in events {
        let (start_resolution, end_resolution, start_date, end_date) = if event.all_day {
            (
                None,
                None,
                calendar_date(&event.start),
                calendar_date(&event.end),
            )
        } else {
            (
                Some(calendar_resolution(&event.start)?),
                Some(calendar_resolution(&event.end)?),
                None,
                None,
            )
        };
        out.push(CalendarEvent {
            uid: event.uid,
            summary: event.summary,
            start_resolution,
            end_resolution,
            start_date,
            end_date,
            status: event.status.to_owned(),
            all_day: event.all_day,
            recurrence_rule: event.recurrence_rule,
        });
    }
    Ok(out)
}

fn calendar_date(when: &guion_ical::When) -> Option<(i32, u8, u8)> {
    match when {
        guion_ical::When::Date { year, month, day } => Some((*year, *month, *day)),
        guion_ical::When::Time(_) => None,
    }
}

fn calendar_resolution(when: &guion_ical::When) -> Result<TemporalResolution, ServiceError> {
    let guion_ical::When::Time(time) = when else {
        return Err(ServiceError::new(
            "E_ICAL_DATE",
            "a timed calendar value is a date",
        ));
    };
    let kind = match time.instants.len() {
        0 => "gap",
        1 => "exact",
        _ => "fold",
    };
    let mut unix_microseconds = Vec::with_capacity(time.instants.len());
    for second in &time.instants {
        unix_microseconds.push(second.checked_mul(1_000_000).ok_or_else(|| {
            ServiceError::new(
                "E_TIME_RANGE",
                "calendar instant exceeds the supported range",
            )
        })?);
    }
    let [year, month, day, hour, minute, second] = time.local;
    Ok(TemporalResolution {
        kind,
        local: LocalDateTime {
            year: i64::from(year),
            month: i64::from(month),
            day: i64::from(day),
            hour: i64::from(hour),
            minute: i64::from(minute),
            second: i64::from(second),
            microsecond: 0,
        },
        timezone: time.timezone.clone(),
        unix_microseconds,
    })
}
