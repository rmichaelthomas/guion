//! Machine code for the updates of rows and of lists that `native_rows` runs: the common case,
//! a list and a row nothing else holds, is done here, and everything else by the runtime.

use super::*;
use cranelift_codegen::ir::{
    condcodes::IntCC, types, BlockArg, FuncRef, InstBuilder, MemFlagsData, StackSlotData,
    StackSlotKind, Value as IrValue,
};
use cranelift_frontend::FunctionBuilder;

/// The runtime functions behind these updates, by their place in `COLLECTION_HELPERS`.
pub(super) const TAKE_ROW: usize = 0;
pub(super) const PUT_ROW: usize = 1;
pub(super) const ROWS_ENTER: usize = 2;
pub(super) const LIST_PUSH_HELD: usize = 3;
pub(super) const LIST_SET_HELD: usize = 4;
pub(super) const LIST_INSERT: usize = 5;
pub(super) const LIST_REMOVE: usize = 6;
pub(super) const HOLDS_VALUE: usize = 7;
pub(super) const ROW_ALONE: usize = 8;
pub(super) const UPDATE_PATH: usize = 9;
pub(super) const MAP_LIST: usize = 10;
pub(super) const MAP_ITEM: usize = 11;
pub(super) const LISTS_EQUAL: usize = 12;
pub(super) const LEND: usize = 13;
pub(super) const UNLEND: usize = 14;

/// Where the marks of a list descriptor start: `owned`, `copy_on_write`, `inline_storage` and
/// `row`, a byte each, read as one word.
const MARKS: i32 = std::mem::offset_of!(NativeIntList, owned) as i32;
const LEN: i32 = std::mem::offset_of!(NativeIntList, len) as i32;
const DATA: i32 = std::mem::offset_of!(NativeIntList, data) as i32;

const _: () = {
    let owned = std::mem::offset_of!(NativeIntList, owned);
    assert!(std::mem::offset_of!(NativeIntList, copy_on_write) == owned + 1);
    assert!(std::mem::offset_of!(NativeIntList, inline_storage) == owned + 2);
    assert!(std::mem::offset_of!(NativeIntList, row) == owned + 3);
    assert!(std::mem::offset_of!(NativeHandleList, owned) == owned);
    assert!(
        std::mem::offset_of!(NativeHandleList, len) == std::mem::offset_of!(NativeIntList, len)
    );
    assert!(
        std::mem::offset_of!(NativeHandleList, data) == std::mem::offset_of!(NativeIntList, data)
    );
    assert!(std::mem::offset_of!(NativeFloatList, owned) == owned);
    assert!(std::mem::offset_of!(NativeFloatList, row) == owned + 3);
    assert!(std::mem::offset_of!(NativeFloatList, len) == std::mem::offset_of!(NativeIntList, len));
    assert!(
        std::mem::offset_of!(NativeFloatList, data) == std::mem::offset_of!(NativeIntList, data)
    );
};

/// 1 (as an `I8`) where nothing in `others` is the handle `value`.
fn none_is(builder: &mut FunctionBuilder<'_>, value: IrValue, others: &[IrValue]) -> IrValue {
    let mut free = builder.ins().iconst(types::I8, 1);
    for other in others {
        let differs = builder.ins().icmp(IntCC::NotEqual, *other, value);
        free = builder.ins().band(free, differs);
    }
    free
}

/// 1 (as an `I64`) where something in `others` is the handle `value`.
pub(super) fn emit_held(
    builder: &mut FunctionBuilder<'_>,
    value: IrValue,
    others: &[IrValue],
) -> IrValue {
    let free = none_is(builder, value, others);
    let held = builder.ins().icmp_imm_s(IntCC::Equal, free, 0);
    builder.ins().uextend(types::I64, held)
}

/// 1 where the marks say that nothing outside the function holds the list, not even a closure.
fn owned(builder: &mut FunctionBuilder<'_>, marks: IrValue) -> IrValue {
    let low = builder.ins().band_imm_u(marks, 0xFFFF);
    builder.ins().icmp_imm_s(IntCC::Equal, low, 1)
}

fn marks_of(builder: &mut FunctionBuilder<'_>, list: IrValue) -> IrValue {
    builder
        .ins()
        .load(types::I32, MemFlagsData::new(), list, MARKS)
}

pub(super) fn item_address(
    builder: &mut FunctionBuilder<'_>,
    list: IrValue,
    index: IrValue,
) -> IrValue {
    let data = builder
        .ins()
        .load(types::I64, MemFlagsData::new(), list, DATA);
    let offset = builder.ins().ishl_imm_u(index, 3);
    builder.ins().iadd(data, offset)
}

pub(super) fn within(builder: &mut FunctionBuilder<'_>, list: IrValue, index: IrValue) -> IrValue {
    let len = builder
        .ins()
        .load(types::I64, MemFlagsData::new(), list, LEN);
    builder.ins().icmp(IntCC::UnsignedLessThan, index, len)
}

/// The words the runtime is handed: the list, then the names it could be held by.
fn spill(builder: &mut FunctionBuilder<'_>, first: IrValue, rest: &[&[IrValue]]) -> IrValue {
    let count = 1 + rest.iter().map(|names| names.len()).sum::<usize>();
    let slot = builder.create_sized_stack_slot(StackSlotData::new(
        StackSlotKind::ExplicitSlot,
        (count * 8) as u32,
        3,
    ));
    let words = builder.ins().stack_addr(types::I64, slot, 0);
    builder.ins().store(MemFlagsData::new(), first, words, 0);
    for (at, name) in rest.iter().flat_map(|names| names.iter()).enumerate() {
        builder
            .ins()
            .store(MemFlagsData::new(), *name, words, ((at + 1) * 8) as i32);
    }
    words
}

/// How many names of lists of rows, and of lists of such lists, the runtime is handed, in one
/// word (`crate::name_counts`).
fn name_counts(
    builder: &mut FunctionBuilder<'_>,
    outers: &[IrValue],
    planes: &[IrValue],
) -> IrValue {
    builder.ins().iconst(
        types::I64,
        (outers.len() | planes.len() << crate::PLANE_NAMES_SHIFT) as i64,
    )
}

/// `TakeItem` on the list of rows `outer`: the row (0 when the interpreter must run the function)
/// and the list the local holds from then on.
pub(super) fn emit_take_row(
    builder: &mut FunctionBuilder<'_>,
    helper: FuncRef,
    arena: IrValue,
    outer: IrValue,
    index: IrValue,
    [outers, planes, rows]: [&[IrValue]; 3],
) -> (IrValue, IrValue) {
    let done = builder.create_block();
    builder.append_block_param(done, types::I64);
    builder.append_block_param(done, types::I64);
    let slow = builder.create_block();
    builder.set_cold_block(slow);
    let in_list = builder.create_block();
    let taken = builder.create_block();

    let marks = marks_of(builder, outer);
    let sole = owned(builder, marks);
    let free = none_is(builder, outer, outers);
    let inside = within(builder, outer, index);
    let sole = builder.ins().band(sole, free);
    let sole = builder.ins().band(sole, inside);
    builder.ins().brif(sole, in_list, &[], slow, &[]);

    builder.switch_to_block(in_list);
    builder.seal_block(in_list);
    let address = item_address(builder, outer, index);
    let row = builder
        .ins()
        .load(types::I64, MemFlagsData::new(), address, 0);
    let marks = marks_of(builder, row);
    let mark = builder.ins().ushr_imm_u(marks, 24);
    let sole = builder
        .ins()
        .icmp_imm_s(IntCC::Equal, mark, i64::from(crate::ROW_SOLE));
    let free = none_is(builder, row, rows);
    let sole = builder.ins().band(sole, free);
    builder.ins().brif(sole, taken, &[], slow, &[]);

    builder.switch_to_block(taken);
    builder.seal_block(taken);
    let hole = builder.ins().iconst(types::I64, crate::row_hole());
    builder.ins().store(MemFlagsData::new(), hole, address, 0);
    // The list lets go of the row, and nothing outside the function holds it.
    let kept = builder.ins().band_imm_u(marks, 0x00FF_FF00);
    let marks = builder.ins().bor_imm_u(kept, 1);
    builder.ins().store(MemFlagsData::new(), marks, row, MARKS);
    builder
        .ins()
        .jump(done, &[BlockArg::Value(row), BlockArg::Value(outer)]);

    builder.switch_to_block(slow);
    builder.seal_block(slow);
    let words = spill(builder, outer, &[outers, planes, rows]);
    let outer_count = name_counts(builder, outers, planes);
    let row_count = builder.ins().iconst(types::I64, rows.len() as i64);
    let call = builder
        .ins()
        .call(helper, &[arena, words, outer_count, row_count, index]);
    let row = builder.inst_results(call)[0];
    let outer = builder
        .ins()
        .load(types::I64, MemFlagsData::new(), words, 0);
    builder
        .ins()
        .jump(done, &[BlockArg::Value(row), BlockArg::Value(outer)]);

    builder.switch_to_block(done);
    builder.seal_block(done);
    let results = builder.block_params(done);
    (results[0], results[1])
}

/// `ListSetLocal` on the list of rows `outer`: the list the local holds from then on, 0 when the
/// interpreter must run the function.
pub(super) fn emit_put_row(
    builder: &mut FunctionBuilder<'_>,
    helper: FuncRef,
    arena: IrValue,
    outer: IrValue,
    index: IrValue,
    row: IrValue,
    [outers, planes]: [&[IrValue]; 2],
) -> IrValue {
    let done = builder.create_block();
    builder.append_block_param(done, types::I64);
    let slow = builder.create_block();
    builder.set_cold_block(slow);
    let in_list = builder.create_block();
    let back = builder.create_block();

    let marks = marks_of(builder, outer);
    let sole = owned(builder, marks);
    let free = none_is(builder, outer, outers);
    let inside = within(builder, outer, index);
    let sole = builder.ins().band(sole, free);
    let sole = builder.ins().band(sole, inside);
    builder.ins().brif(sole, in_list, &[], slow, &[]);

    builder.switch_to_block(in_list);
    builder.seal_block(in_list);
    let address = item_address(builder, outer, index);
    let before = builder
        .ins()
        .load(types::I64, MemFlagsData::new(), address, 0);
    let hole = builder.ins().iconst(types::I64, crate::row_hole());
    let was_taken = builder.ins().icmp(IntCC::Equal, before, hole);
    let marks = marks_of(builder, row);
    // Owned, held by no closure, and a row of no list.
    let state = builder.ins().band_imm_u(marks, 0xFF00_FFFF);
    let fresh = builder.ins().icmp_imm_s(IntCC::Equal, state, 1);
    let quick = builder.ins().band(was_taken, fresh);
    builder.ins().brif(quick, back, &[], slow, &[]);

    builder.switch_to_block(back);
    builder.seal_block(back);
    builder.ins().store(MemFlagsData::new(), row, address, 0);
    let kept = builder.ins().band_imm_u(marks, 0x00FF_0000);
    let marks = builder
        .ins()
        .bor_imm_u(kept, i64::from(crate::ROW_SOLE) << 24);
    builder.ins().store(MemFlagsData::new(), marks, row, MARKS);
    builder.ins().jump(done, &[BlockArg::Value(outer)]);

    builder.switch_to_block(slow);
    builder.seal_block(slow);
    let words = spill(builder, outer, &[outers, planes]);
    let count = name_counts(builder, outers, planes);
    let call = builder
        .ins()
        .call(helper, &[arena, words, count, index, row]);
    let updated = builder.inst_results(call)[0];
    builder.ins().jump(done, &[BlockArg::Value(updated)]);

    builder.switch_to_block(done);
    builder.seal_block(done);
    builder.block_params(done)[0]
}

/// `ListSetLocal` on a row taken out of a list: the row the local holds from then on, 0 when the
/// interpreter must run the function.
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_set_row_item(
    builder: &mut FunctionBuilder<'_>,
    helper: FuncRef,
    arena: IrValue,
    row: IrValue,
    index: IrValue,
    value: IrValue,
    kind: i64,
    rows: &[IrValue],
    counted: bool,
) -> IrValue {
    let done = builder.create_block();
    builder.append_block_param(done, types::I64);
    let slow = builder.create_block();
    // The runtime looks at a text or a record before it is kept.
    let number = kind < crate::NATIVE_LIST_HANDLE_KIND;
    if !counted && number {
        builder.set_cold_block(slow);
        let quick = builder.create_block();
        let marks = marks_of(builder, row);
        let sole = owned(builder, marks);
        let free = none_is(builder, row, rows);
        let inside = within(builder, row, index);
        let sole = builder.ins().band(sole, free);
        let sole = builder.ins().band(sole, inside);
        builder.ins().brif(sole, quick, &[], slow, &[]);
        builder.switch_to_block(quick);
        builder.seal_block(quick);
        let address = item_address(builder, row, index);
        builder.ins().store(MemFlagsData::new(), value, address, 0);
        builder.ins().jump(done, &[BlockArg::Value(row)]);
    } else {
        // Every update is counted for the profile, so the runtime makes it.
        builder.ins().jump(slow, &[]);
    }
    builder.switch_to_block(slow);
    builder.seal_block(slow);
    let held = emit_held(builder, row, rows);
    let kind = builder.ins().iconst(types::I64, kind);
    let call = builder
        .ins()
        .call(helper, &[arena, row, index, value, kind, held]);
    let updated = builder.inst_results(call)[0];
    builder.ins().jump(done, &[BlockArg::Value(updated)]);
    builder.switch_to_block(done);
    builder.seal_block(done);
    builder.block_params(done)[0]
}

/// 1 (as an `I64`) where one of `held`, what the function holds and the type of each, is the map
/// or set `value` or holds it inside.
pub(super) fn emit_value_holders(
    builder: &mut FunctionBuilder<'_>,
    holds: FuncRef,
    arena: IrValue,
    value: IrValue,
    ty: &Type,
    held: &[(&Type, IrValue)],
    records: &[guion_model::RecordDefinition],
) -> IrValue {
    let mut found = builder.ins().iconst(types::I64, 0);
    for (holder, name) in held {
        // A map read out of another value has a handle of its own, so the runtime compares what
        // the handles name.
        if *holder == ty || may_contain_value(holder, ty, records) {
            let call = builder.ins().call(holds, &[arena, *name, value]);
            let inside = builder.inst_results(call)[0];
            found = builder.ins().bor(found, inside);
        }
    }
    found
}

/// Before an update of the row `row` under a name of its own: marks it as held by nothing but the
/// function's names when no list of rows holds it any more. `at` is where it was in the list it
/// was read out of. 0 (as an `I64`) when the interpreter must run the function.
pub(super) fn emit_row_alone(
    builder: &mut FunctionBuilder<'_>,
    helper: FuncRef,
    arena: IrValue,
    row: IrValue,
    at: IrValue,
    [outers, planes]: [&[IrValue]; 2],
) -> IrValue {
    let done = builder.create_block();
    builder.append_block_param(done, types::I64);
    let look = builder.create_block();
    let marks = marks_of(builder, row);
    // A row of no list, which nothing outside the function holds.
    let state = builder.ins().band_imm_u(marks, 0xFF00_FFFF);
    let alone = builder.ins().icmp_imm_s(IntCC::Equal, state, 1);
    let one = builder.ins().iconst(types::I64, 1);
    builder
        .ins()
        .brif(alone, done, &[BlockArg::Value(one)], look, &[]);
    builder.switch_to_block(look);
    builder.seal_block(look);
    let words = spill(builder, row, &[outers, planes]);
    let count = name_counts(builder, outers, planes);
    let call = builder.ins().call(helper, &[arena, words, count, at]);
    let known = builder.inst_results(call)[0];
    builder.ins().jump(done, &[BlockArg::Value(known)]);
    builder.switch_to_block(done);
    builder.seal_block(done);
    builder.block_params(done)[0]
}

/// A number read of the value under `key` in `map` where the map holds it (`read` and `index` are
/// what `native_map_item` takes): the word, and 0 when the interpreter must run the function.
pub(super) fn emit_map_item(
    builder: &mut FunctionBuilder<'_>,
    helper: FuncRef,
    arena: IrValue,
    (map, key): (IrValue, IrValue),
    read: i64,
    index: IrValue,
) -> (IrValue, IrValue) {
    let slot =
        builder.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 8, 3));
    let output = builder.ins().stack_addr(types::I64, slot, 0);
    let read = builder.ins().iconst(types::I64, read);
    let call = builder
        .ins()
        .call(helper, &[arena, map, key, index, read, output]);
    let known = builder.inst_results(call)[0];
    let word = builder
        .ins()
        .load(types::I64, MemFlagsData::new(), output, 0);
    (word, known)
}

/// An update inside the map `root` (see `paths`): the map the local holds from then on, 0 when
/// the interpreter must run the function. `words` are the operands, then the names that may hold
/// something the update changes.
pub(super) fn emit_update_path(
    builder: &mut FunctionBuilder<'_>,
    helper: FuncRef,
    arena: IrValue,
    plan: &crate::PathPlan,
    root: IrValue,
    words: &[IrValue],
) -> IrValue {
    let words_at = spill(builder, root, &[words]);
    let plan = builder
        .ins()
        .iconst(types::I64, std::ptr::from_ref(plan) as usize as i64);
    let count = builder.ins().iconst(types::I64, words.len() as i64 + 1);
    let call = builder.ins().call(helper, &[arena, plan, words_at, count]);
    builder.inst_results(call)[0]
}
