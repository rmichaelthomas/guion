//! Running the items of `parallel_map` and `try_parallel_map` on the page's Web Workers.
//!
//! A run that asks for it (`capabilities` lists `guion:parallel_map`, browser ABI 1.1) pauses at a
//! `parallel_map` whose function cannot reach an outside effect. The pause is an ordinary pending
//! call named `guion:parallel_map` with one Text argument: a JSON document that holds the function,
//! the values it captured, the items and the allowance the call may use. The page runs each item
//! with `execute_item_v1` in a worker (a VM instance of its own), and resumes with one Text result:
//! a JSON array with an outcome per item. The VM combines them in index order, against what the items
//! before each one left, exactly as it combines the items it runs itself, and runs any item that does
//! not fit, and every item after it, itself. A page that cannot run the items answers with an error,
//! or an empty array, and the VM runs them all.

use super::*;
use guion_json::json;
use guion_vm_core::{ItemUsage, OffloadItem, OffloadRequest};

/// The reserved host function name of the pause.
pub(crate) const CALL: &str = "guion:parallel_map";

const OPEN: WireCeilings = WireCeilings::RAISED;

fn wire_to_json(wire: &WireValue) -> Option<JsonValue> {
    let bytes = guion_json::to_vec(wire).ok()?;
    guion_json::from_slice::<JsonValue>(&bytes).ok()
}

fn json_to_wire(value: &JsonValue) -> Option<WireValue> {
    let bytes = guion_json::to_vec(value).ok()?;
    read_request(&bytes, WireValue::read).ok()
}

fn encode(value: &Value, records: &[RecordDefinition]) -> Option<JsonValue> {
    let mut nodes = 0;
    let wire = encode_wire_value_within(value, records, 0, &mut nodes, OPEN).ok()?;
    wire_to_json(&wire)
}

fn decode(value: &JsonValue, records: &[RecordDefinition]) -> Option<Value> {
    let wire = json_to_wire(value)?;
    let mut nodes = 0;
    decode_wire_value_within(wire, records, 0, &mut nodes, OPEN).ok()
}

fn limits_json(limits: &VmLimits) -> JsonValue {
    json!({
        "allocation": limits.allocation_limit_bytes as u64,
        "callDepth": limits.call_depth_limit as u64,
        "output": limits.output_limit_bytes as u64,
        "integerDigits": limits.max_integer_digits as u64,
        "text": limits.max_text_bytes as u64,
        "collection": limits.max_collection_items as u64,
        "file": limits.max_file_bytes as u64,
    })
}

fn limits_from(value: &JsonValue) -> Option<VmLimits> {
    let number = |name: &str| {
        value
            .get(name)
            .and_then(JsonValue::as_u64)
            .map(|n| n as usize)
    };
    Some(VmLimits {
        allocation_limit_bytes: number("allocation")?,
        call_depth_limit: number("callDepth")?,
        output_limit_bytes: number("output")?,
        max_integer_digits: number("integerDigits")?,
        max_text_bytes: number("text")?,
        max_collection_items: number("collection")?,
        max_file_bytes: number("file")?,
    })
}

/// The pending call's argument, or `None` when the call cannot be sent (a value the wire cannot
/// carry, or a document larger than the response may be); the VM then runs the items itself.
pub(crate) fn request_payload(
    request: &OffloadRequest,
    records: &[RecordDefinition],
    ceilings: WireCeilings,
) -> Option<String> {
    let captured = request
        .captured
        .iter()
        .map(|value| encode(value, records))
        .collect::<Option<Vec<_>>>()?;
    let items = request
        .items
        .iter()
        .map(|value| encode(value, records))
        .collect::<Option<Vec<_>>>()?;
    let document = json!({
        "function": request.function as u64,
        "depth": request.depth as u64,
        "stepAllowance": request.step_allowance,
        "instructionLimit": request.instruction_limit,
        "allocation": request.allocation as u64,
        "allocationLimit": request.allocation_limit as u64,
        "allocationFloor": request.allocation_floor as u64,
        "limits": limits_json(&request.limits),
        "captured": captured,
        "items": items,
    });
    let text = guion_json::to_vec(&document).ok()?;
    // The response carries the text inside a string, which may grow it by escapes.
    (text.len() <= ceilings.response_bytes / 2)
        .then(|| String::from_utf8(text).ok())
        .flatten()
}

fn span_json(span: &Span) -> JsonValue {
    json!([
        u64::from(span.source_id),
        span.start as u64,
        span.end as u64,
        span.line as u64,
        span.column as u64
    ])
}

fn span_from(value: &JsonValue) -> Option<Span> {
    let part = |index: usize| value.get(index).and_then(JsonValue::as_u64);
    Some(Span {
        source_id: u32::try_from(part(0)?).ok()?,
        start: part(1)? as usize,
        end: part(2)? as usize,
        line: part(3)? as usize,
        column: part(4)? as usize,
    })
}

fn usage_json(usage: &ItemUsage) -> JsonValue {
    json!({
        "start": usage.start as u64,
        "low": usage.low as u64,
        "end": usage.end as u64,
        "refused": usage.refused,
    })
}

fn item_json(item: &OffloadItem, records: &[RecordDefinition]) -> JsonValue {
    let mut document = match &item.result {
        Ok(value) => match encode(value, records) {
            Some(value) => json!({ "ok": true, "value": value }),
            None => return json!({ "unusable": true }),
        },
        Err(error) => json!({
            "ok": false,
            "code": error.code.as_str(),
            "message": error.message.as_str(),
            "trace": error.trace.iter().map(span_json).collect::<Vec<_>>(),
        }),
    };
    document["stdout"] = JsonValue::from(item.output.as_str());
    document["steps"] = JsonValue::from(item.steps_used);
    document["usage"] = usage_json(&item.usage);
    document
}

/// The results the page sent back, in index order up to the first item it could not run.
pub(crate) fn parse_results(text: &str, records: &[RecordDefinition]) -> Vec<OffloadItem> {
    let Ok(JsonValue::Array(entries)) = guion_json::from_slice::<JsonValue>(text.as_bytes()) else {
        return Vec::new();
    };
    let mut items = Vec::with_capacity(entries.len());
    for entry in &entries {
        let Some(item) = parse_item(entry, records) else {
            break;
        };
        items.push(item);
    }
    items
}

fn parse_item(entry: &JsonValue, records: &[RecordDefinition]) -> Option<OffloadItem> {
    let usage = entry.get("usage")?;
    let part = |name: &str| {
        usage
            .get(name)
            .and_then(JsonValue::as_u64)
            .map(|n| n as usize)
    };
    let usage = ItemUsage {
        start: part("start")?,
        low: part("low")?,
        end: part("end")?,
        refused: usage.get("refused")?.as_bool()?,
    };
    let result = if entry.get("ok")?.as_bool()? {
        Ok(decode(entry.get("value")?, records)?)
    } else {
        let mut error = RuntimeError::new(
            entry.get("code")?.as_str()?,
            entry.get("message")?.as_str()?,
            Span::default(),
        );
        error.trace = entry
            .get("trace")?
            .as_array()?
            .iter()
            .map(span_from)
            .collect::<Option<Vec<_>>>()?;
        Err(error)
    };
    Some(OffloadItem {
        result,
        output: entry.get("stdout")?.as_str()?.to_owned(),
        steps_used: entry.get("steps")?.as_u64()?,
        usage,
    })
}

/// Run one item in this instance (a worker's own VM) and describe what happened.
///
/// The request is `{"function", "depth", "stepAllowance", "instructionLimit", "allocation",
/// "allocationLimit", "allocationFloor", "limits", "arguments": [wire values]}`: the pause's
/// document with the captured values followed by one item as the arguments.
pub fn execute_item_request(artifact_bytes: &[u8], request_json: &[u8]) -> Vec<u8> {
    let failure = |message: &str| {
        guion_json::to_vec(&json!({ "ok": false, "unusable": true, "message": message }))
            .unwrap_or_default()
    };
    if request_json.len() > MAX_RAISED_REQUEST_BYTES || artifact_bytes.len() > MAX_ARTIFACT_BYTES {
        return failure("input exceeds the browser ABI limit");
    }
    let Ok(request) = guion_json::from_slice::<JsonValue>(request_json) else {
        return failure("the item request is not JSON");
    };
    let Ok(artifact) = Artifact::from_bytes(artifact_bytes) else {
        return failure("the artifact does not read");
    };
    let number = |name: &str| request.get(name).and_then(JsonValue::as_u64);
    let (Some(function), Some(depth), Some(step_allowance), Some(instruction_limit)) = (
        number("function"),
        number("depth"),
        number("stepAllowance"),
        number("instructionLimit"),
    ) else {
        return failure("the item request is incomplete");
    };
    let (Some(allocation), Some(allocation_limit), Some(allocation_floor)) = (
        number("allocation"),
        number("allocationLimit"),
        number("allocationFloor"),
    ) else {
        return failure("the item request is incomplete");
    };
    let Some(limits) = request.get("limits").and_then(limits_from) else {
        return failure("the item request has no limits");
    };
    let Some(arguments) = request.get("arguments").and_then(JsonValue::as_array) else {
        return failure("the item request has no arguments");
    };
    let Some(arguments) = arguments
        .iter()
        .map(|argument| decode(argument, &artifact.records))
        .collect::<Option<Vec<_>>>()
    else {
        return failure("an argument is not a value the wire carries");
    };
    let records = artifact.records.clone();
    let mut host = PortableHost::new(Arc::new(artifact), limits);
    let request = OffloadRequest {
        function: function as usize,
        captured: Vec::new(),
        items: Vec::new(),
        depth: depth as usize,
        step_allowance,
        instruction_limit,
        allocation: allocation as usize,
        allocation_limit: allocation_limit as usize,
        allocation_floor: allocation_floor as usize,
        limits,
    };
    let item = host.run_parallel_item(function as usize, arguments, depth as usize, &request);
    guion_json::to_vec(&item_json(&item, &records)).unwrap_or_default()
}

/// The worker's export: like `execute_artifact_v1`, for one item. Returns 0 and leaves the
/// description of the item at `result_response_ptr/len`.
///
/// # Safety
/// Both pointers must refer to live buffers returned by `allocate_input` with their original
/// lengths, and those buffers must not be released until this function returns.
#[no_mangle]
pub unsafe extern "C" fn execute_item_v1(
    artifact_pointer: u32,
    artifact_length: u32,
    request_pointer: u32,
    request_length: u32,
) -> u32 {
    reset_result();
    let response = if artifact_pointer == 0
        || request_pointer == 0
        || !is_live_input(artifact_pointer, artifact_length)
        || !is_live_input(request_pointer, request_length)
    {
        guion_json::to_vec(&json!({ "ok": false, "unusable": true, "message": "bad pointers" }))
            .unwrap_or_default()
    } else {
        let artifact =
            std::slice::from_raw_parts(artifact_pointer as *const u8, artifact_length as usize);
        let request =
            std::slice::from_raw_parts(request_pointer as *const u8, request_length as usize);
        execute_item_request(artifact, request)
    };
    store_response(&response);
    0
}
