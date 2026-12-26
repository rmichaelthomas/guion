//! For the tests that patch an older format number into a current artifact: the standard library
//! modules hold every function, so a current artifact may carry instructions from formats the
//! test is not about. They are swapped for a plain `Pop` here; the bytes are only read back to
//! check one reader gate, never run.

#![allow(dead_code)]

use guion_model::{Artifact, Op};

/// Replaces every `Op::Frames` (format 113), every instruction for showing values (format 117) and
/// the bidirectional instructions (format 118) with `Op::Pop`.
pub fn replace_newer_ops(artifact: &mut Artifact) {
    for function in &mut artifact.functions {
        for instruction in &mut function.code {
            if matches!(
                instruction.op,
                Op::Frames(_)
                    | Op::Show(_)
                    | Op::Format(_)
                    | Op::AssertFail { .. }
                    | Op::AssertValues
                    | Op::UnicodeBidiLevels
                    | Op::UnicodeBidiReorder
            ) {
                instruction.op = Op::Pop;
            }
        }
    }
}
