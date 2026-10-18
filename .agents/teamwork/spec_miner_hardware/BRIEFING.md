# BRIEFING — 2026-10-18T11:22:00Z

## Mission
Conduct an exhaustive white-box and black-box gap audit of VectraFW (#![no_std] multi-core firmware) against hardware reference specs and architectural documents.

## 🔒 My Identity
- Archetype: teamwork_preview_spec_miner
- Roles: Specification Miner, Hardware/Firmware Auditor
- Working directory: /root/code/.agents/teamwork/spec_miner_hardware
- Original parent: 868d4479-e99f-45d1-b7d2-9472458a6bf3
- Milestone: Hardware & Firmware Specification Mining

## 🔒 Key Constraints
- Zero load cells on hotend carriage; under-bed 4-point piezoresistive bridge latch on !PB4 (200g - 216g) via Sub-MCU U7 (STS8G1K08A).
- Physical limit microswitches on !eboard:PA15 (X), !eboard:PB11 (Y), and PB15 (Z) with mandatory Z -> X -> Y homing sequence (bed drops to Z=220 mm before CoreXY travel); zero StallGuard sensorless homing.
- TMC2209 single-wire UART addressing: X on PC2, Y on PA4, Z on PC5, Extruder on eboard:PB10 (Addr 0x00, Rsense = 0.100 Ohm). Extruder enable pin on !eboard:PB12.
- Mainboard 350W PSU power governor enforcing a strict 330W (94.3%) ceiling by dynamically throttling bed PWM over UART5 (PB9 / TIM4_CH4).
- Vector tables, interrupt handlers, LIS2DW12TR SPI1 DMA, and GIC-400 UART1 toolhead IRQ.
- Do NOT modify any code. Read-only.
- Report all findings with line citations in analysis.md and handoff.md.

## Current Parent
- Conversation ID: 868d4479-e99f-45d1-b7d2-9472458a6bf3
- Updated: 2026-10-18T11:22:00Z

## Task Summary
- **What to build**: Exhaustive specification gap audit report (analysis.md) and handoff (handoff.md) covering hardware traits, register bitfields, GPIO pinouts, clocks, DMA channels, and strict negative hardware constraints.
- **Success criteria**: Complete line-by-line verification against audited hardware reference specs, discovery of missing/unmodeled registers, bitfields, opcodes, or features, and clean-room pure Rust requirements.
- **Interface contracts**: PROJECT.md, SCOPE.md, hardware specifications.
- **Code layout**: /root/code/crates/*, /root/code/firmware/*

## Key Decisions Made
- Audit complete. Exhaustive white-box and black-box analysis performed.
- Detailed report written to `/root/code/.agents/teamwork/spec_miner_hardware/analysis.md`.
- Handoff report written to `/root/code/.agents/teamwork/spec_miner_hardware/handoff.md`.

## Artifact Index
- /root/code/.agents/teamwork/spec_miner_hardware/analysis.md — Detailed gap audit report
- /root/code/.agents/teamwork/spec_miner_hardware/handoff.md — 5-component handoff report
- /root/code/.agents/teamwork/spec_miner_hardware/progress.md — Heartbeat & execution log
- /root/code/.agents/teamwork/spec_miner_hardware/DISPATCH.md — Dispatch log
