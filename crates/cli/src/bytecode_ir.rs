//! JSON interchange format used by a Guion-written compiler to hand verified
//! bytecode IR to the stage-zero artifact writer.
use std::{collections::BTreeMap, fs};

use guion_json::Value as Json;
use guion_model::{
    ArrayFunction, Artifact, BigInt, CodecFunction, CryptoFunction, ElementType, ExternalFunction,
    ExternalKind, Float64, FsFunction, Function, Instruction, MathFunction, NetFunction, Op,
    ProcessFunction, RecordDefinition, RecordField, RegexFunction, Span, TlsFunction, Type, Value,
};

pub fn assemble_file(input: &str, output: &str) -> Result<(), String> {
    let bytes = fs::read(input).map_err(|error| format!("cannot read IR `{input}`: {error}"))?;
    let json: Json = guion_json::from_slice(&bytes)
        .map_err(|error| format!("invalid IR JSON `{input}`: {error}"))?;
    let artifact = assemble(&json)?;
    let encoded = artifact
        .to_bytes()
        .map_err(|error| format!("invalid bytecode IR: {}: {}", error.code, error.message))?;
    fs::write(output, encoded).map_err(|error| format!("cannot write artifact `{output}`: {error}"))
}

fn assemble(json: &Json) -> Result<Artifact, String> {
    let object = json.as_object().ok_or("IR root must be an object")?;
    if required_str(object.get("schema"), "schema")? != "guion-bytecode-ir/v1" {
        return Err("unsupported IR schema; expected `guion-bytecode-ir/v1`".into());
    }
    let source_name = optional_str(object.get("source_name"), "generated.gu")?;
    let entry = required_str(object.get("entry"), "entry")?.to_owned();
    let records = parse_records(object.get("records"))?;
    let externals = parse_externals(object.get("externals"))?;
    let raw_functions = object
        .get("functions")
        .and_then(Json::as_array)
        .ok_or("IR field `functions` must be an array")?;
    let names = raw_functions
        .iter()
        .enumerate()
        .map(|(index, raw)| {
            let function = raw
                .as_object()
                .ok_or_else(|| format!("function {index} must be an object"))?;
            required_str(function.get("name"), "function.name").map(str::to_owned)
        })
        .collect::<Result<Vec<_>, _>>()?;

    let mut functions = Vec::with_capacity(raw_functions.len());
    for (index, raw) in raw_functions.iter().enumerate() {
        let function = raw
            .as_object()
            .ok_or_else(|| format!("function {index} must be an object"))?;
        let name = names[index].clone();
        let parameters = string_array(function.get("parameters"), "function.parameters")?
            .iter()
            .map(|ty| parse_type(ty))
            .collect::<Result<Vec<_>, _>>()?;
        let result = parse_type(required_str(function.get("result"), "function.result")?)?;
        let local_count = required_usize(function.get("local_count"), "function.local_count")?;
        let raw_code = function
            .get("code")
            .and_then(Json::as_array)
            .ok_or_else(|| format!("function `{name}` field `code` must be an array"))?;
        let mut labels = BTreeMap::new();
        let mut executable_pc = 0usize;
        for (pc, instruction) in raw_code.iter().enumerate() {
            let object = instruction
                .as_object()
                .ok_or_else(|| format!("instruction {pc} in `{name}` must be an object"))?;
            let op = required_str(object.get("op"), "instruction.op")?;
            if op == "Label" {
                let label = required_usize(object.get("id"), "Label.id")?;
                if labels.insert(label, executable_pc).is_some() {
                    return Err(format!("duplicate label {label} in function `{name}`"));
                }
            } else {
                executable_pc = executable_pc.saturating_add(1);
            }
        }
        let mut code = Vec::with_capacity(executable_pc);
        for (pc, instruction) in raw_code.iter().enumerate() {
            let object = instruction
                .as_object()
                .expect("instruction object checked above");
            if required_str(object.get("op"), "instruction.op")? != "Label" {
                code.push(parse_instruction(
                    instruction,
                    pc,
                    &names,
                    &records,
                    &externals,
                    &labels,
                )?);
            }
        }
        functions.push(Function {
            name,
            parameters,
            result,
            local_count,
            code,
        });
    }
    let artifact = Artifact {
        format_version: Artifact::CURRENT_VERSION,
        build_metadata: None,
        compiled_source_sha256: None,
        source_name: source_name.clone(),
        sources: vec![source_name],
        entry,
        functions,
        externals,
        records,
    };
    // Artifact::to_bytes performs the authoritative control-flow, local,
    // operand, and function-reference verification before serialization.
    Ok(artifact)
}

fn parse_instruction(
    raw: &Json,
    pc: usize,
    functions: &[String],
    records: &[RecordDefinition],
    externals: &[ExternalFunction],
    labels: &BTreeMap<usize, usize>,
) -> Result<Instruction, String> {
    let object = raw
        .as_object()
        .ok_or_else(|| format!("instruction {pc} must be an object"))?;
    let op_name = required_str(object.get("op"), "instruction.op")?;
    let op = match op_name {
        "ConstInt" => Op::Const(Value::Int(
            BigInt::parse(required_str(object.get("value"), "ConstInt.value")?)
                .map_err(|e| format!("invalid integer at instruction {pc}: {e}"))?,
        )),
        "ConstBool" => Op::Const(Value::Bool(
            object
                .get("value")
                .and_then(Json::as_bool)
                .ok_or("ConstBool.value must be boolean")?,
        )),
        "ConstText" => Op::Const(Value::Text(
            required_str(object.get("value"), "ConstText.value")?
                .to_owned()
                .into(),
        )),
        "ConstFloat64" => {
            let value = required_str(object.get("value"), "ConstFloat64.value")?
                .parse::<f64>()
                .map_err(|error| format!("invalid Float64 at instruction {pc}: {error}"))?;
            Op::Const(Value::Float64(
                Float64::new(value).ok_or("Float64 IR constants must be finite")?,
            ))
        }
        "ConstUnit" => Op::Const(Value::Unit),
        "Load" => Op::Load(required_usize(object.get("local"), "Load.local")?),
        "Store" => Op::Store(required_usize(object.get("local"), "Store.local")?),
        "Pop" => Op::Pop,
        "Add" => Op::Add,
        "Subtract" => Op::Subtract,
        "Multiply" => Op::Multiply,
        "Divide" => Op::Divide,
        "IntegerDivide" => Op::IntegerDivide,
        "FloorDivide" => Op::FloorDivide,
        "Remainder" => Op::Remainder,
        "Negate" => Op::Negate,
        "Not" => Op::Not,
        "Equal" => Op::Equal,
        "NotEqual" => Op::NotEqual,
        "Less" => Op::Less,
        "LessEqual" => Op::LessEqual,
        "Greater" => Op::Greater,
        "GreaterEqual" => Op::GreaterEqual,
        "Jump" => Op::Jump(jump_target(object, "Jump", labels)?),
        "JumpIfFalse" => Op::JumpIfFalse(jump_target(object, "JumpIfFalse", labels)?),
        "Call" => {
            let target = required_str(object.get("function"), "Call.function")?;
            let index = functions
                .iter()
                .position(|name| name == target)
                .ok_or_else(|| format!("Call.function references unknown function `{target}`"))?;
            Op::Call(index, required_usize(object.get("argc"), "Call.argc")?)
        }
        "PythonCall" | "PythonCallKw" => {
            let name = required_str(object.get("function"), "PythonCall.function")?;
            let index = externals
                .iter()
                .position(|external| external.name == name)
                .ok_or_else(|| {
                    format!("{op_name}.function references unknown external `{name}`")
                })?;
            let argc = required_usize(object.get("argc"), "PythonCall.argc")?;
            if op_name == "PythonCall" {
                Op::PythonCall(index, argc)
            } else {
                Op::PythonCallKw(
                    index,
                    argc,
                    string_array(object.get("keyword_names"), "PythonCallKw.keyword_names")?,
                )
            }
        }
        "HostCall" => {
            let name = required_str(object.get("function"), "HostCall.function")?;
            let index = externals
                .iter()
                .position(|external| external.name == name)
                .ok_or_else(|| format!("HostCall.function references unknown external `{name}`"))?;
            Op::HostCall(index, required_usize(object.get("argc"), "HostCall.argc")?)
        }
        "MakeRecord" => {
            let name = required_str(object.get("record"), "MakeRecord.record")?;
            let index = records
                .iter()
                .position(|record| record.name == name)
                .ok_or_else(|| format!("MakeRecord references unknown record `{name}`"))?;
            Op::MakeRecord(
                index,
                required_usize(object.get("count"), "MakeRecord.count")?,
            )
        }
        "GetField" => {
            let name = required_str(object.get("record"), "GetField.record")?;
            let record = records
                .iter()
                .position(|record| record.name == name)
                .ok_or_else(|| format!("GetField references unknown record `{name}`"))?;
            let field_name = required_str(object.get("field"), "GetField.field")?;
            let field = records[record]
                .fields
                .iter()
                .position(|field| field.name == field_name)
                .ok_or_else(|| {
                    format!("GetField references unknown field `{name}.{field_name}`")
                })?;
            Op::GetField(record, field)
        }
        "MapRecordGet" | "MapRecordSet" => {
            let record_name = required_str(object.get("record"), "MapRecord.record")?;
            let record = records
                .iter()
                .position(|record| record.name == record_name)
                .ok_or_else(|| format!("MapRecord references unknown record `{record_name}`"))?;
            let field_name = required_str(object.get("field"), "MapRecord.field")?;
            let field = records[record]
                .fields
                .iter()
                .position(|field| field.name == field_name)
                .ok_or_else(|| {
                    format!("MapRecord references unknown field `{record_name}.{field_name}`")
                })?;
            let nested = match object.get("nested") {
                Some(value) => value
                    .as_bool()
                    .ok_or_else(|| "MapRecord.nested must be a Boolean".to_string())?,
                None => false,
            };
            if op_name == "MapRecordGet" {
                Op::MapRecordGet(record, field, nested)
            } else {
                Op::MapRecordSet(record, field, nested)
            }
        }
        "Print" => Op::Print,
        "PrintErr" => Op::PrintErr,
        "Return" => Op::Return,
        "Length" => Op::Length,
        "Index" => Op::Index,
        "MakeList" => Op::MakeList(required_usize(object.get("count"), "MakeList.count")?),
        "MakeMap" => Op::MakeMap(required_usize(object.get("count"), "MakeMap.count")?),
        "MakeTypedList" => Op::MakeTypedList(parse_type(required_str(
            object.get("item_type"),
            "MakeTypedList.item_type",
        )?)?),
        "MakeTypedMap" => Op::MakeTypedMap(parse_type(required_str(
            object.get("item_type"),
            "MakeTypedMap.item_type",
        )?)?),
        "MapKeys" => Op::MapKeys,
        "MapSet" => Op::MapSet,
        "MapHas" => Op::MapHas,
        "ListPush" => Op::ListPush,
        "ListPushLocal" => {
            Op::ListPushLocal(required_usize(object.get("local"), "ListPushLocal.local")?)
        }
        "ParallelMap" => {
            let name = required_str(object.get("function"), "ParallelMap.function")?;
            let index = functions
                .iter()
                .position(|function| function == name)
                .ok_or_else(|| {
                    format!("ParallelMap.function references unknown function `{name}`")
                })?;
            Op::ParallelMap(index)
        }
        "SortBy" => {
            let name = required_str(object.get("function"), "SortBy.function")?;
            let index = functions
                .iter()
                .position(|function| function == name)
                .ok_or_else(|| format!("SortBy.function references unknown function `{name}`"))?;
            Op::SortBy(index)
        }
        "MakeFn" => {
            let name = required_str(object.get("function"), "MakeFn.function")?;
            let index = functions
                .iter()
                .position(|function| function == name)
                .ok_or_else(|| format!("MakeFn.function references unknown function `{name}`"))?;
            Op::MakeFn(index)
        }
        "MakeClosure" => {
            let name = required_str(object.get("function"), "MakeClosure.function")?;
            let index = functions
                .iter()
                .position(|function| function == name)
                .ok_or_else(|| {
                    format!("MakeClosure.function references unknown function `{name}`")
                })?;
            Op::MakeClosure(
                index,
                required_usize(object.get("captured"), "MakeClosure.captured")?,
            )
        }
        "CallFn" => Op::CallFn(required_usize(object.get("argc"), "CallFn.argc")?),
        "HigherOrder" => {
            let kind = required_str(object.get("kind"), "HigherOrder.kind")?;
            Op::HigherOrder(
                guion_model::HigherOrderKind::from_name(kind)
                    .ok_or_else(|| format!("unknown HigherOrder.kind `{kind}`"))?,
            )
        }
        "SortByKey" => {
            let name = required_str(object.get("function"), "SortByKey.function")?;
            let index = functions
                .iter()
                .position(|function| function == name)
                .ok_or_else(|| {
                    format!("SortByKey.function references unknown function `{name}`")
                })?;
            Op::SortByKey(index)
        }
        "SortByIntKey" => {
            let name = required_str(object.get("function"), "SortByIntKey.function")?;
            let index = functions
                .iter()
                .position(|function| function == name)
                .ok_or_else(|| {
                    format!("SortByIntKey.function references unknown function `{name}`")
                })?;
            Op::SortByIntKey(index)
        }
        "MergeSortedByIntKey" => {
            let name = required_str(object.get("function"), "MergeSortedByIntKey.function")?;
            let index = functions
                .iter()
                .position(|function| function == name)
                .ok_or_else(|| {
                    format!("MergeSortedByIntKey.function references unknown function `{name}`")
                })?;
            Op::MergeSortedByIntKey(index)
        }
        "ListSet" => Op::ListSet,
        "ListSetLocal" => {
            Op::ListSetLocal(required_usize(object.get("local"), "ListSetLocal.local")?)
        }
        "ArraySetLocal" => {
            Op::ArraySetLocal(required_usize(object.get("local"), "ArraySetLocal.local")?)
        }
        other if guion_model::FramesFunction::from_op_name(other).is_some() => Op::Frames(
            guion_model::FramesFunction::from_op_name(other).expect("checked by the guard"),
        ),
        other if guion_model::ParquetFunction::from_op_name(other).is_some() => Op::Parquet(
            guion_model::ParquetFunction::from_op_name(other).expect("checked by the guard"),
        ),
        other if guion_model::CollectionFunction::from_op_name(other).is_some() => Op::Collection(
            guion_model::CollectionFunction::from_op_name(other).expect("checked by the guard"),
        ),
        other if guion_model::CollectionFunction::from_local_op_name(other).is_some() => {
            Op::CollectionLocal(
                guion_model::CollectionFunction::from_local_op_name(other)
                    .expect("checked by the guard"),
                required_usize(object.get("local"), "CollectionLocal.local")?,
            )
        }
        other if guion_model::ListFunction::from_op_name(other).is_some() => {
            Op::List(guion_model::ListFunction::from_op_name(other).expect("checked by the guard"))
        }
        other if other.starts_with("Array") && other.contains('.') => {
            let (function, element) = ArrayFunction::parse_instruction_name(other)
                .ok_or_else(|| format!("unsupported IR opcode `{other}` at instruction {pc}"))?;
            Op::Array(function, element)
        }
        "FloatSqrt" => Op::FloatSqrt,
        "JsonParse" => Op::JsonParse,
        "JsonStringify" => Op::JsonStringify,
        "JsonStringifyPairs" => Op::JsonStringifyPairs,
        "JsonNull" => Op::JsonNull,
        "JsonBool" => Op::JsonBool,
        "JsonInt" => Op::JsonInt,
        "JsonFloat" => Op::JsonFloat,
        "JsonText" => Op::JsonText,
        "JsonArray" => Op::JsonArray,
        "JsonObject" => Op::JsonObject,
        "JsonPush" => Op::JsonPush,
        "JsonPushLocal" => {
            Op::JsonPushLocal(required_usize(object.get("local"), "JsonPushLocal.local")?)
        }
        "JsonSetLocal" => {
            Op::JsonSetLocal(required_usize(object.get("local"), "JsonSetLocal.local")?)
        }
        "JsonSet" => Op::JsonSet,
        "JsonGet" => Op::JsonGet,
        "JsonIndex" => Op::JsonIndex,
        "JsonHas" => Op::JsonHas,
        "JsonLength" => Op::JsonLength,
        "JsonAsText" => Op::JsonAsText,
        "JsonAsInt" => Op::JsonAsInt,
        "JsonAsFloat" => Op::JsonAsFloat,
        "JsonAsBool" => Op::JsonAsBool,
        "JsonIsNull" => Op::JsonIsNull,
        "TextChars" => Op::TextChars,
        "TextSlice" => Op::TextSlice,
        "TextJoin" => Op::TextJoin,
        "TextFind" => Op::TextFind,
        "TextSplit" => Op::TextSplit,
        "TextReplace" => Op::TextReplace,
        "TextTrim" => Op::TextTrim,
        "IntToFloat" => Op::IntToFloat,
        "FloatToInt" => Op::FloatToInt,
        "NumberToText" => Op::NumberToText,
        "RandomMix" => Op::RandomMix,
        "RandomSeed" => Op::RandomSeed,
        "RandomAdvance" => Op::RandomAdvance,
        "RandomBits" => Op::RandomBits,
        "RandomUnitFloat" => Op::RandomUnitFloat,
        "RandomBelow" => Op::RandomBelow,
        "BytesFromInts" => Op::BytesFromInts,
        "BytesFromText" => Op::BytesFromText,
        "BytesJoin" => Op::BytesJoin,
        "Float64Bits" => Op::Float64Bits,
        "FileOpenLines" => Op::FileOpenLines,
        "FileNextLine" => Op::FileNextLine,
        "FileClose" => Op::FileClose,
        "CsvOpen" => Op::CsvOpen,
        "CsvNext" => Op::CsvNext,
        "CsvEncode" => Op::CsvEncode,
        "CsvReadColumns" => Op::CsvReadColumns,
        "SortNatural" => Op::SortNatural,
        "JsonTryGet" => Op::JsonTryGet,
        "JsonTryGetInt" => Op::JsonTryGetInt,
        "JsonTryGetText" => Op::JsonTryGetText,
        "JsonTryIndex" => Op::JsonTryIndex,
        "JsonTryText" => Op::JsonTryText,
        "JsonTryInt" => Op::JsonTryInt,
        "JsonTryBool" => Op::JsonTryBool,
        "JsonTryFloat" => Op::JsonTryFloat,
        "TimeParseDate" => Op::TimeParseDate,
        "TimeParseTimestamp" => Op::TimeParseTimestamp,
        "TimeFormatUtc" => Op::TimeFormatUtc,
        "TimeFormatUtcDate" => Op::TimeFormatUtcDate,
        "UnixTimeMs" => Op::UnixTimeMs,
        "TimeTodayLocal" => Op::TimeTodayLocal,
        "TimeResolveLocal" => Op::TimeResolveLocal,
        "TimeZoneDataVersion" => Op::TimeZoneDataVersion,
        "SemVerParse" => Op::SemVerParse,
        "SemVerCompare" => Op::SemVerCompare,
        "CliParse" => Op::CliParse,
        "FsWalk" => Op::FsWalk,
        "ListGetOption" => Op::ListGetOption,
        "MapGetOption" => Op::MapGetOption,
        "TextParseInt" => Op::TextParseInt,
        "TextParseFloat" => Op::TextParseFloat,
        "TextCaseFold" => Op::TextCaseFold,
        "TextCollapseWhitespace" => Op::TextCollapseWhitespace,
        "TextNormalize" => Op::TextNormalize,
        "RandomBytes" => Op::RandomBytes,
        "Sleep" => Op::Sleep,
        "TextLower" => Op::TextLower,
        "TextUpper" => Op::TextUpper,
        "IntToTextRadix" => Op::IntToTextRadix,
        "TextParseIntRadix" => Op::TextParseIntRadix,
        "JsonKeys" => Op::JsonKeys,
        "JsonKeysInOrder" => Op::JsonKeysInOrder,
        "FileOpenWriter" => Op::FileOpenWriter,
        "FileWrite" => Op::FileWrite,
        "FileCloseWriter" => Op::FileCloseWriter,
        "ZstdCompress" => Op::ZstdCompress,
        "ZstdDecompress" => Op::ZstdDecompress,
        "SnappyCompress" => Op::SnappyCompress,
        "SnappyDecompress" => Op::SnappyDecompress,
        "Lz4Compress" => Op::Lz4Compress,
        "Lz4Decompress" => Op::Lz4Decompress,
        "ParquetSchema" => Op::ParquetSchema,
        "ParquetRows" => Op::ParquetRows,
        "ParquetReadColumns" => Op::ParquetReadColumns,
        "ParquetReadColumnsBytes" => Op::ParquetReadColumnsBytes,
        "ParquetWriteColumns" => Op::ParquetWriteColumns,
        "JsonStringifyPretty" => Op::JsonStringifyPretty,
        "JsonStringifyWith" => Op::JsonStringifyWith,
        "JsonReformat" => Op::JsonReformat,
        "JsonKeysOrdered" => Op::JsonKeysOrdered,
        "TomlParseWith" => Op::TomlParseWith,
        "TomlGetJson" => Op::TomlGetJson,
        "TomlPutJson" => Op::TomlPutJson,
        "TomlRemove" => Op::TomlRemove,
        "TomlFromJson" => Op::TomlFromJson,
        "TomlKind" => Op::TomlKind,
        "TomlGetFloat" => Op::TomlGetFloat,
        "TomlGetDatetime" => Op::TomlGetDatetime,
        "TomlPutFloat" => Op::TomlPutFloat,
        "TomlPutDatetime" => Op::TomlPutDatetime,
        "TomlVersion" => Op::TomlVersion,
        "TomlLen" => Op::TomlLen,
        "TomlGetInstant" => Op::TomlGetInstant,
        "UnicodeCase" => Op::UnicodeCase,
        "UnicodeIsNormalized" => Op::UnicodeIsNormalized,
        "UnicodeSegments" => Op::UnicodeSegments,
        "UnicodeWidth" => Op::UnicodeWidth,
        "UnicodeProperty" => Op::UnicodeProperty,
        "UnicodeFlag" => Op::UnicodeFlag,
        "UnicodeLookup" => Op::UnicodeLookup,
        "UnicodeCompare" => Op::UnicodeCompare,
        "UnicodeSortKey" => Op::UnicodeSortKey,
        "UnicodeCaselessEq" => Op::UnicodeCaselessEq,
        "UnicodeVersion" => Op::UnicodeVersion,
        "UnicodeLocales" => Op::UnicodeLocales,
        "UnicodeBidiLevels" => Op::UnicodeBidiLevels,
        "UnicodeBidiReorder" => Op::UnicodeBidiReorder,
        "StdinReadLine" => Op::StdinReadLine,
        "StdinReadAll" => Op::StdinReadAll,
        "CryptoHmacSha256" => Op::CryptoHmacSha256,
        "CryptoVerifyHmacSha256" => Op::CryptoVerifyHmacSha256,
        "SqliteOpen" => Op::SqliteOpen,
        "SqliteBegin" => Op::SqliteBegin,
        "SqliteBeginRead" => Op::SqliteBeginRead,
        "LogAppend" => Op::LogAppend,
        "LogDefaultLevel" => Op::LogDefaultLevel,
        "GzipCompress" => Op::GzipCompress,
        "GzipDecompress" => Op::GzipDecompress,
        "ZlibCompress" => Op::ZlibCompress,
        "ZlibDecompress" => Op::ZlibDecompress,
        "YamlParse" => Op::YamlParse,
        "SqliteExecute" => Op::SqliteExecute,
        "SqliteQuery" => Op::SqliteQuery,
        "SqliteCommit" => Op::SqliteCommit,
        "SqliteRollback" => Op::SqliteRollback,
        "SqliteClose" => Op::SqliteClose,
        "TomlParse" => Op::TomlParse,
        "TomlHas" => Op::TomlHas,
        "TomlGetText" => Op::TomlGetText,
        "TomlGetTextList" => Op::TomlGetTextList,
        "TomlKeys" => Op::TomlKeys,
        "TomlGetInt" => Op::TomlGetInt,
        "TomlGetBool" => Op::TomlGetBool,
        "TomlPutText" => Op::TomlPutText,
        "TomlPutInt" => Op::TomlPutInt,
        "TomlPutBool" => Op::TomlPutBool,
        "TomlRender" => Op::TomlRender,
        "CalendarParse" => Op::CalendarParse,
        "Args" => Op::Args,
        "ArgsFrom" => Op::ArgsFrom,
        "ReadText" => Op::ReadText,
        "WriteText" => Op::WriteText,
        "WriteTextAtomic" => Op::WriteTextAtomic,
        "ReadBytes" => Op::ReadBytes,
        "WriteBytes" => Op::WriteBytes,
        "Environment" => Op::Environment,
        "MakeNone" => Op::MakeNone,
        "MakeSome" => Op::MakeSome,
        "IsSome" => Op::IsSome,
        "MakeOk" => Op::MakeOk,
        "MakeErr" => Op::MakeErr,
        "IsOk" => Op::IsOk,
        "Unwrap" => Op::Unwrap,
        "GetError" => Op::GetError,
        "TryResult" => Op::TryResult,
        "TaskIndex" => Op::TaskIndex,
        "TaskCode" => Op::TaskCode,
        "TaskMessage" => Op::TaskMessage,
        "FileErrorCode" => Op::FileErrorCode,
        "FileErrorMessage" => Op::FileErrorMessage,
        "FileErrorLine" => Op::FileErrorLine,
        "FileErrorColumn" => Op::FileErrorColumn,
        "HttpErrorCode" => Op::HttpErrorCode,
        "HttpErrorMessage" => Op::HttpErrorMessage,
        "HttpGet" => Op::HttpGet,
        "HttpRequest" => Op::HttpRequest,
        "HttpRequestWithTimeout" => Op::HttpRequestWithTimeout,
        "HttpRequestBytes" => Op::HttpRequestBytes,
        "JsonErrorCode" => Op::JsonErrorCode,
        "JsonErrorMessage" => Op::JsonErrorMessage,
        "JsonErrorLine" => Op::JsonErrorLine,
        "JsonErrorColumn" => Op::JsonErrorColumn,
        "JsonIntColumn" => Op::JsonIntColumn,
        "JsonTextCategories" => Op::JsonTextCategories,
        "JsonAsIntList" => Op::JsonAsIntList,
        "JsonProjectColumns" => Op::JsonProjectColumns,
        "JsonTextCategoriesValues" => Op::JsonTextCategoriesValues,
        "Assert" => Op::Assert,
        "AssertValues" => Op::AssertValues,
        "Format" => Op::Format(required_str(object.get("spec"), "Format.spec")?.to_owned()),
        "AssertFail" => Op::AssertFail {
            operands: object.get("operands").and_then(Json::as_bool) == Some(true),
            message: object.get("message").and_then(Json::as_bool) == Some(true),
        },
        other if guion_model::HttpStreamFunction::from_op_name(other).is_some() => Op::HttpStream(
            guion_model::HttpStreamFunction::from_op_name(other).expect("checked by the guard"),
        ),
        other if guion_model::ShowFunction::from_op_name(other).is_some() => {
            Op::Show(guion_model::ShowFunction::from_op_name(other).expect("checked by the guard"))
        }
        other => match (
            MathFunction::from_op_name(other),
            CodecFunction::from_op_name(other),
            FsFunction::from_op_name(other),
            RegexFunction::from_op_name(other),
            ProcessFunction::from_op_name(other),
            NetFunction::from_op_name(other),
            TlsFunction::from_op_name(other),
        ) {
            (Some(function), _, _, _, _, _, _) => Op::Math(function),
            (None, Some(function), _, _, _, _, _) => Op::Codec(function),
            (None, None, Some(function), _, _, _, _) => Op::Fs(function),
            (None, None, None, Some(function), _, _, _) => Op::Regex(function),
            (None, None, None, None, Some(function), _, _) => Op::Process(function),
            (None, None, None, None, None, Some(function), _) => Op::Net(function),
            (None, None, None, None, None, None, Some(function)) => Op::Tls(function),
            (None, None, None, None, None, None, None) => {
                match CryptoFunction::from_op_name(other) {
                    Some(function) => Op::Crypto(function),
                    None => match guion_model::ZstdFunction::from_op_name(other) {
                        Some(function) => Op::Zstd(function),
                        None => match guion_model::BrotliFunction::from_op_name(other) {
                            Some(function) => Op::Brotli(function),
                            None => match guion_model::DeflateFunction::from_op_name(other) {
                                Some(function) => Op::Deflate(function),
                                None if guion_model::ArchiveFunction::from_op_name(other)
                                    .is_some() =>
                                {
                                    Op::Archive(
                                        guion_model::ArchiveFunction::from_op_name(other).unwrap(),
                                    )
                                }
                                None => match Op::format_100_from_op_name(other) {
                                    Some(op) => op,
                                    None => {
                                        return Err(format!(
                                            "unsupported IR opcode `{op_name}` at instruction {pc}"
                                        ))
                                    }
                                },
                            },
                        },
                    },
                }
            }
        },
    };
    let span = match object.get("span") {
        Some(span) => {
            let span = span
                .as_object()
                .ok_or("instruction.span must be an object")?;
            Span {
                source_id: optional_usize(span.get("source_id"), 0, "span.source_id")? as u32,
                start: optional_usize(span.get("start"), 0, "span.start")?,
                end: optional_usize(span.get("end"), 0, "span.end")?,
                line: optional_usize(span.get("line"), 1, "span.line")?,
                column: optional_usize(span.get("column"), pc + 1, "span.column")?,
            }
        }
        None => Span {
            source_id: 0,
            start: 0,
            end: 0,
            line: 1,
            column: pc + 1,
        },
    };
    Ok(Instruction { op, span })
}

fn jump_target(
    instruction: &guion_json::Map<String, Json>,
    operation: &str,
    labels: &BTreeMap<usize, usize>,
) -> Result<usize, String> {
    if let Some(label) = instruction.get("label_id") {
        let label = required_usize(Some(label), &format!("{operation}.label_id"))?;
        return labels
            .get(&label)
            .copied()
            .ok_or_else(|| format!("{operation} references undefined label {label}"));
    }
    required_usize(instruction.get("target"), &format!("{operation}.target"))
}

fn parse_type(input: &str) -> Result<Type, String> {
    match input.trim() {
        "Int" => Ok(Type::Int),
        "Float64" => Ok(Type::Float64),
        "Bool" => Ok(Type::Bool),
        "Text" => Ok(Type::Text),
        "Bytes" => Ok(Type::Bytes),
        "Json" => Ok(Type::Json),
        "JsonError" => Ok(Type::JsonError),
        "FileError" => Ok(Type::FileError),
        "HttpError" => Ok(Type::HttpError),
        "FileReader" | "FileWriter" | "Db" | "Transaction" | "TomlDocument" | "XmlDocument"
        | "XmlReader" | "XmlWriter" => Ok(Type::NativeResource(input.trim().to_owned())),
        "TaskError" => Ok(Type::TaskError),
        "Unit" => Ok(Type::Unit),
        other if other.starts_with("fn(") => {
            // `fn(A, B) -> R`: the parameter list closes at the matching parenthesis.
            let mut depth = 0usize;
            let mut close = None;
            for (index, byte) in other.bytes().enumerate().skip(2) {
                match byte {
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            close = Some(index);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let close = close.ok_or_else(|| format!("unterminated function type `{other}`"))?;
            let result = other[close + 1..]
                .trim_start()
                .strip_prefix("->")
                .ok_or_else(|| format!("function type needs `->`: `{other}`"))?;
            let mut parameters = Vec::new();
            let mut rest = other[3..close].trim();
            while !rest.is_empty() {
                let split = top_level_type_comma(rest).unwrap_or(rest.len());
                parameters.push(parse_type(&rest[..split])?);
                rest = rest.get(split + 1..).unwrap_or("").trim();
            }
            Ok(Type::Fn(parameters, Box::new(parse_type(result)?)))
        }
        other if other.starts_with("Array[") && other.ends_with(']') => {
            ElementType::from_name(&other[6..other.len() - 1])
                .map(Type::Array)
                .ok_or_else(|| format!("unknown array element type in `{other}`"))
        }
        other if other.starts_with("List[") && other.ends_with(']') => Ok(Type::List(Box::new(
            parse_type(&other[5..other.len() - 1])?,
        ))),
        other if other.starts_with("Map[") && other.ends_with(']') => {
            let inner = &other[4..other.len() - 1];
            let value_type = if let Some(split) = top_level_type_comma(inner) {
                let key_type = inner[..split].trim();
                if key_type != "Text" {
                    return Err(format!("Map key type must be Text, got `{key_type}`"));
                }
                &inner[split + 1..]
            } else {
                inner
            };
            Ok(Type::Map(Box::new(parse_type(value_type)?)))
        }
        other if other.starts_with("Option[") && other.ends_with(']') => Ok(Type::Option(
            Box::new(parse_type(&other[7..other.len() - 1])?),
        )),
        other if other.starts_with("Result[") && other.ends_with(']') => {
            let inner = &other[7..other.len() - 1];
            let split = top_level_type_comma(inner)
                .ok_or_else(|| format!("Result type needs two arguments: `{other}`"))?;
            Ok(Type::Result(
                Box::new(parse_type(inner[..split].trim())?),
                Box::new(parse_type(inner[split + 1..].trim())?),
            ))
        }
        other if other.starts_with("Record[") && other.ends_with(']') => {
            Ok(Type::Record(other[7..other.len() - 1].to_owned()))
        }
        other => Err(format!("unsupported IR type `{other}`")),
    }
}

fn top_level_type_comma(input: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (index, byte) in input.bytes().enumerate() {
        match byte {
            b'[' | b'(' => depth += 1,
            b']' | b')' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => return Some(index),
            _ => {}
        }
    }
    None
}

fn parse_records(value: Option<&Json>) -> Result<Vec<RecordDefinition>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or("IR field `records` must be an array")?;
    items
        .iter()
        .enumerate()
        .map(|(index, raw)| {
            let object = raw
                .as_object()
                .ok_or_else(|| format!("record {index} must be an object"))?;
            let name = required_str(object.get("name"), "record.name")?.to_owned();
            let fields = object
                .get("fields")
                .and_then(Json::as_array)
                .ok_or_else(|| format!("record `{name}` field `fields` must be an array"))?
                .iter()
                .map(|raw_field| {
                    let field = raw_field
                        .as_object()
                        .ok_or("record field must be an object")?;
                    Ok(RecordField {
                        name: required_str(field.get("name"), "record field.name")?.to_owned(),
                        ty: parse_type(required_str(field.get("type"), "record field.type")?)?,
                        labels: Vec::new(),
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            // The variants of an enum's record, `{"name": "Circle", "fields": 1}` each.
            let variants = object
                .get("variants")
                .and_then(Json::as_array)
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .map(|raw_variant| {
                    let variant = raw_variant
                        .as_object()
                        .ok_or("record variant must be an object")?;
                    Ok((
                        required_str(variant.get("name"), "record variant.name")?.to_owned(),
                        required_usize(variant.get("fields"), "record variant.fields")?,
                    ))
                })
                .collect::<Result<Vec<_>, String>>()?;
            Ok(RecordDefinition {
                name: guion_model::RecordName::of_enum(name, variants),
                fields,
            })
        })
        .collect()
}

fn parse_externals(value: Option<&Json>) -> Result<Vec<ExternalFunction>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or("IR field `externals` must be an array")?;
    items
        .iter()
        .enumerate()
        .map(|(index, raw)| {
            let object = raw
                .as_object()
                .ok_or_else(|| format!("external {index} must be an object"))?;
            let name = required_str(object.get("name"), "external.name")?.to_owned();
            let parameters = string_array(object.get("parameters"), "external.parameters")?
                .iter()
                .map(|ty| parse_type(ty))
                .collect::<Result<Vec<_>, _>>()?;
            let parameter_names =
                string_array(object.get("parameter_names"), "external.parameter_names")?;
            if parameters.len() != parameter_names.len() {
                return Err(format!(
                    "external `{name}` parameter names and types have different lengths"
                ));
            }
            let kind = match object.get("kind").map(Json::as_str) {
                None | Some(Some("python")) => ExternalKind::Python,
                Some(Some("host")) => ExternalKind::Host,
                Some(_) => {
                    return Err(format!(
                        "external `{name}` kind must be \"python\" or \"host\""
                    ));
                }
            };
            Ok(ExternalFunction {
                kind,
                name,
                module: required_str(object.get("module"), "external.module")?.to_owned(),
                callable: required_str(object.get("callable"), "external.callable")?.to_owned(),
                parameter_names,
                parameters,
                result: parse_type(required_str(object.get("result"), "external.result")?)?,
            })
        })
        .collect()
}

fn required_str<'a>(value: Option<&'a Json>, field: &str) -> Result<&'a str, String> {
    value
        .and_then(Json::as_str)
        .ok_or_else(|| format!("IR field `{field}` must be a string"))
}
fn optional_str(value: Option<&Json>, default: &str) -> Result<String, String> {
    value
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or("IR field `source_name` must be a string".into())
        })
        .unwrap_or_else(|| Ok(default.to_owned()))
}
fn string_array(value: Option<&Json>, field: &str) -> Result<Vec<String>, String> {
    value
        .and_then(Json::as_array)
        .ok_or_else(|| format!("IR field `{field}` must be an array"))?
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("IR field `{field}` items must be strings"))
        })
        .collect()
}
fn required_usize(value: Option<&Json>, field: &str) -> Result<usize, String> {
    value
        .and_then(Json::as_u64)
        .and_then(|number| usize::try_from(number).ok())
        .ok_or_else(|| format!("IR field `{field}` must be a non-negative integer"))
}
fn optional_usize(value: Option<&Json>, default: usize, field: &str) -> Result<usize, String> {
    value
        .map(|_| required_usize(value, field))
        .unwrap_or(Ok(default))
}
