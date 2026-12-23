//! One cold block per way out of a compiled function.
//!
//! A function leaves machine code through a few blocks every overflow, range and cancellation
//! check branches to, and each check tells the block where it was. Handed over as block
//! parameters, those words made the register allocator join the value of every check into one
//! ever longer set of live ranges, a cost that grew with the square of the number of checks: a
//! function of 10,000 statements took seconds. Here each check branches to a block of its own
//! that writes the words to the frame, so nothing is joined, and the work the exit needs is out
//! of the way of the code that does not take it.
//!
//! The blocks reach the exit in groups, each group's joining block passing on to the one before
//! it. The register allocator finds the block that comes before all the ways into a block by
//! walking up from each, so with every check leading to one block it walked the whole function
//! for each check; now it walks a group.

use cranelift_codegen::cursor::{Cursor, FuncCursor};
use cranelift_codegen::ir::{
    types, Block, BlockArg, Function, InstBuilder, StackSlotData, StackSlotKind, Type, Value,
};

/// How many ways out share a joining block.
const GROUP: usize = 64;

/// Rewrites every branch that passes words to one of `exits`.
pub(super) fn split(function: &mut Function, pointer: Type, exits: &[Block]) {
    let words = exits
        .iter()
        .map(|exit| function.dfg.block_params(*exit).len())
        .max()
        .unwrap_or(0);
    if words == 0 {
        return;
    }
    let slot = function.create_sized_stack_slot(StackSlotData::new(
        StackSlotKind::ExplicitSlot,
        (words * 8) as u32,
        3,
    ));
    let mut branches = Vec::new();
    for block in function.layout.blocks() {
        let Some(branch) = function.layout.last_inst(block) else {
            continue;
        };
        let destinations = function.dfg.insts[branch]
            .branch_destination(&function.dfg.jump_tables, &function.dfg.exception_tables);
        for (at, destination) in destinations.iter().enumerate() {
            let exit = destination.block(&function.dfg.value_lists);
            if !exits.contains(&exit) {
                continue;
            }
            let values: Vec<Value> = destination
                .args(&function.dfg.value_lists)
                .filter_map(|argument| match argument {
                    BlockArg::Value(value) => Some(value),
                    _ => None,
                })
                .collect();
            branches.push((branch, at, exit, values));
        }
    }
    // Of each exit: how many ways lead to it so far, and the block the present group joins at.
    let mut joins: Vec<(usize, Block)> = exits.iter().map(|exit| (0, *exit)).collect();
    for (branch, at, exit, values) in branches {
        let Some((ways, join)) = exits
            .iter()
            .position(|known| *known == exit)
            .and_then(|known| joins.get_mut(known))
        else {
            continue;
        };
        if *ways == GROUP {
            let next = function.dfg.make_block();
            function.layout.append_block(next);
            function.layout.set_cold(next);
            let mut cursor = FuncCursor::new(function).at_bottom(next);
            cursor.ins().jump(*join, &[]);
            (*ways, *join) = (0, next);
        }
        *ways += 1;
        let join = *join;
        let cold = function.dfg.make_block();
        function.layout.append_block(cold);
        function.layout.set_cold(cold);
        let mut cursor = FuncCursor::new(function).at_bottom(cold);
        cursor.set_srcloc(Default::default());
        for (word, value) in values.iter().enumerate() {
            cursor
                .ins()
                .stack_store(pointer, *value, slot, (word * 8) as i32);
        }
        cursor.ins().jump(join, &[]);
        let to_cold = function.dfg.block_call(cold, &[]);
        let dfg = &mut function.dfg;
        dfg.insts[branch].branch_destination_mut(&mut dfg.jump_tables, &mut dfg.exception_tables)
            [at] = to_cold;
    }
    for exit in exits {
        let parameters: Vec<Value> = function
            .dfg
            .detach_block_params(*exit)
            .as_slice(&function.dfg.value_lists)
            .to_vec();
        let mut cursor = FuncCursor::new(function).at_first_insertion_point(*exit);
        for (word, parameter) in parameters.into_iter().enumerate() {
            let loaded = cursor
                .ins()
                .stack_load(pointer, types::I64, slot, (word * 8) as i32);
            cursor.func.dfg.change_to_alias(parameter, loaded);
        }
    }
}
