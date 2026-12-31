//! For the tests that patch an older format number into a current artifact: the standard library
//! modules hold every function, so a current artifact may carry instructions from formats the
//! test is not about. They are swapped for a plain `Pop` here; the bytes are only read back to
//! check one reader gate, never run.

#![allow(dead_code)]

use guion_model::{Artifact, CodecFunction, Op, TlsFunction};

/// Replaces with `Op::Pop` every `Op::Frames` (format 113), rotation of integers (format 111), every
/// instruction for showing values and for constants (format 117), the bidirectional instructions
/// (format 118) and those for TLS on an open connection, for HTTP responses read as they arrive and for
/// RSA and P-256 private keys (format 119).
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
                    | Op::Constant(_)
                    | Op::Codec(CodecFunction::IntRotateLeft | CodecFunction::IntRotateRight)
                    | Op::UnicodeBidiLevels
                    | Op::UnicodeBidiReorder
                    | Op::HttpStream(_)
                    | Op::Tls(TlsFunction::Upgrade | TlsFunction::ServerEndPoint)
            ) || matches!(instruction.op, Op::Crypto(function) if function.needs_host())
            {
                instruction.op = Op::Pop;
            }
        }
    }
}
