## 2026-10-18T03:20:05Z
You are explorer_m1_1, an exploration agent for Milestone 1 (Hardware Vectors).
Working directory: /root/code/.agents/teamwork/explorer_m1_1
Workspace root: /root/code
Identity: teamwork_preview_explorer

OBJECTIVE:
Investigate and design the exact code changes needed for Mainboard and Toolhead interrupt vector tables:
1. Mainboard Motion MCU (`crates/vectra-mcu-main/src/boot.rs`):
   - Add `VECTOR_EXTI15_10_IRQ_SLOT` (NVIC IRQ 40, slot 16 + 40).
   - Implement `EXTI15_10_IRQHandler` mapping to `on_exti15_pb15_irq` (Z physical limit switch on PB15) and `on_exti14_pb14_irq` (filament runout switch on !PB14).
   - Ensure proper register clearing (EXTI_PR) and vector entry mapping in `__VECTOR_TABLE`.
2. Toolhead MCU (`crates/vectra-mcu-tool/src/boot.rs`):
   - Add `VECTOR_EXTI1_IRQ_SLOT` (NVIC IRQ 7, slot 16 + 7).
   - Implement `EXTI1_IRQHandler` mapping to `eboard:PA1` (LIS2DW12TR FIFO watermark interrupt).
   - Fix `SPI1_DMA_IRQHandler` to pass real DMA buffer data instead of dummy zeroes `[0u8; 6]`.

INPUTS:
- Authoritative User Request: `/root/code/.agents/teamwork/ORIGINAL_REQUEST.md` (MUST READ FIRST)
- Reference Specification Plan: `/root/.gemini/antigravity-cli/brain/554e828f-e299-47dc-962f-ec2ea5cea3c6/full_stack_completion_plan.md`
- Master Project Specification: `/root/code/.agents/teamwork/orchestrator_1/PROJECT.md`
- Codebase paths: `crates/vectra-mcu-main`, `crates/vectra-mcu-tool`, `firmware/mainboard`, `firmware/toolhead`

SCOPE BOUNDARIES:
- Read-only analysis. Do NOT modify source code or tests.
- Write only to `/root/code/.agents/teamwork/explorer_m1_1/`.

OUTPUT REQUIREMENTS:
Write `/root/code/.agents/teamwork/explorer_m1_1/handoff.md` detailing:
1. Exact file locations, line numbers, struct definitions, and code blocks to insert/modify.
2. Verification commands (`cargo test`, `bash scripts/build-bare-metal.sh`).
3. Risk assessment and register safety checks.

When done, send a message to parent orchestrator (conv ID: 9194e827-b596-480d-b99d-2cea46dfbde2).
