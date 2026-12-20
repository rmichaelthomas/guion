//! The effect strings `guion inspect` reports, and which instruction has which. One table serves
//! the inspector, the data-terms surface and the flow analysis, so a kind cannot be reported in
//! one place and unknown in another. The `terms` package keeps the same list; a test compares them.

use guion_model::{FramesFunction, HigherOrderKind, Op, ParquetFunction, ProcessFunction};

/// Every effect string an instruction can have, sorted.
#[cfg(test)]
pub const EFFECT_KINDS: &[&str] = &[
    "clock.read",
    "clock.sleep",
    "concurrency.parallel",
    "filesystem.read",
    "filesystem.write",
    "host.call",
    "network.http",
    "network.socket",
    "output.stderr",
    "output.write",
    "process.arguments",
    "process.environment",
    "process.signals",
    "process.spawn",
    "process.stdin",
    "python.opaque",
];

/// The effects one instruction has where it runs. Calls and function values carry their
/// callee's effects; the inspector joins those along the call graph.
pub fn op_effects(op: &Op) -> &'static [&'static str] {
    match op {
        Op::HigherOrder(HigherOrderKind::ParallelMap | HigherOrderKind::TryParallelMap)
        | Op::ParallelMap(_) => &["concurrency.parallel"],
        Op::Print => &["output.write"],
        Op::PrintErr => &["output.stderr"],
        Op::ReadText
        | Op::ReadBytes
        | Op::FsWalk
        | Op::FileOpenLines
        | Op::CsvOpen
        | Op::CsvReadColumns
        | Op::ParquetSchema
        | Op::ParquetRows
        | Op::ParquetReadColumns
        | Op::Parquet(
            ParquetFunction::Schema | ParquetFunction::Rows | ParquetFunction::ReadColumns,
        )
        | Op::Frames(
            FramesFunction::CsvReadColumnsWith
            | FramesFunction::CsvOpenColumns
            | FramesFunction::ParquetRowGroups
            | FramesFunction::ParquetReadColumnsGroups
            | FramesFunction::PickleTextsRange
            | FramesFunction::SqliteQueryColumns,
        ) => &["filesystem.read"],
        Op::Fs(function) => match (function.writes(), function.also_reads()) {
            (true, true) => &["filesystem.read", "filesystem.write"],
            (true, false) => &["filesystem.write"],
            (false, _) => &["filesystem.read"],
        },
        Op::WriteText
        | Op::WriteTextAtomic
        | Op::WriteBytes
        | Op::FileOpenWriter
        | Op::FileWrite
        | Op::FileCloseWriter
        | Op::ParquetWriteColumns
        | Op::Parquet(ParquetFunction::WriteColumns)
        | Op::Frames(
            FramesFunction::FileWriteBytes
            | FramesFunction::FileCreatePiece
            | FramesFunction::FileFinishPiece
            | FramesFunction::SqliteInsertColumns,
        ) => &["filesystem.write"],
        Op::Net(_) | Op::Tls(_) => &["network.socket"],
        Op::Process(ProcessFunction::Run | ProcessFunction::Start) => &["process.spawn"],
        Op::Process(ProcessFunction::SignalPoll | ProcessFunction::StopRequested) => {
            &["process.signals"]
        }
        Op::Args | Op::ArgsFrom => &["process.arguments"],
        Op::StdinReadLine | Op::StdinReadAll => &["process.stdin"],
        Op::Environment => &["process.environment"],
        // A SQLite database is a file: opening it can create and write it, a statement or
        // transaction that changes it writes, and a query reads.
        Op::SqliteOpen => &["filesystem.read", "filesystem.write"],
        Op::SqliteExecute | Op::SqliteBegin | Op::SqliteCommit | Op::SqliteRollback => {
            &["filesystem.write"]
        }
        Op::SqliteQuery | Op::SqliteBeginRead => &["filesystem.read"],
        Op::LogAppend => &["filesystem.write", "output.write"],
        Op::UnixTimeMs | Op::TimeTodayLocal => &["clock.read"],
        Op::Sleep => &["clock.sleep"],
        Op::HttpGet | Op::HttpRequest | Op::HttpRequestWithTimeout | Op::HttpRequestBytes => {
            &["network.http"]
        }
        Op::PythonCall(..) | Op::PythonCallKw(..) => &["python.opaque"],
        Op::HostCall(..) => &["host.call"],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every quoted `area.name` string in this file's table is one of [`EFFECT_KINDS`], so a
    /// new effect cannot be reported without being listed (and the list is what the terms
    /// package is compared with).
    #[test]
    fn every_effect_string_in_the_table_is_listed() {
        let source = include_str!("effects.rs");
        let table = &source[source.find("pub fn op_effects").unwrap()
            ..source.find("#[cfg(test)]\nmod tests").unwrap()];
        let mut found = std::collections::BTreeSet::new();
        for piece in table.split('"').skip(1).step_by(2) {
            if piece.contains('.') && piece.chars().all(|c| c.is_ascii_lowercase() || c == '.') {
                found.insert(piece);
            }
        }
        assert!(!found.is_empty());
        for kind in &found {
            assert!(
                EFFECT_KINDS.contains(kind),
                "`{kind}` is reported but not in EFFECT_KINDS"
            );
        }
        let mut sorted = EFFECT_KINDS.to_vec();
        sorted.sort_unstable();
        assert_eq!(sorted, EFFECT_KINDS, "EFFECT_KINDS is kept sorted");
        assert_eq!(
            found.len(),
            EFFECT_KINDS.len(),
            "EFFECT_KINDS lists a kind no instruction has"
        );
    }
}
