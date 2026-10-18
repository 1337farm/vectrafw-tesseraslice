## 2026-10-18T11:09:59Z
You are spec_miner_hardware, a teamwork_preview_spec_miner subagent.
Your working directory is: /root/code/.agents/teamwork/spec_miner_hardware
Your identity is: teamwork_preview_spec_miner

MANDATORY FIRST STEP:
Read /root/code/.agents/teamwork/ORIGINAL_REQUEST.md completely before doing anything else.

YOUR TASK:
Conduct an exhaustive white-box and black-box gap audit of VectraFW (#![no_std] multi-core firmware) against:
- /root/code/Flashforge Adventurer 5M (AD5M Non-Pro) Audited Hardware Reference Report.txt
- /root/code/System Architecture Specification_ Bare-Metal Multi-Core Rust Control Stack & Out-of-Core Streaming Slicer (Flashforge Adventurer 5M Target).txt
- /root/code/Technical White Paper_ VectraFW & TesseraSlice Control Stack Architecture.txt

Inspect the implementation crates:
- crates/vectra-core
- crates/vectra-mcu-main
- crates/vectra-mcu-tool
- crates/vectra-host
- crates/vectra-safety
- firmware/ (and firmware/host/)
- scripts/build-bare-metal.sh

Verify line-by-line all hardware traits, register bitfields, GPIO pinouts, clocks, DMA channels, and strict negative hardware constraints:
1. Zero load cells on hotend carriage; under-bed 4-point piezoresistive bridge latch on !PB4 (200g - 216g) via Sub-MCU U7 (STS8G1K08A).
2. Physical limit microswitches on !eboard:PA15 (X), !eboard:PB11 (Y), and PB15 (Z) with mandatory Z -> X -> Y homing sequence (bed drops to Z=220 mm before CoreXY travel); zero StallGuard sensorless homing.
3. TMC2209 single-wire UART addressing: X on PC2, Y on PA4, Z on PC5, Extruder on eboard:PB10 (Addr 0x00, Rsense = 0.100 Ohm). Extruder enable pin on !eboard:PB12.
4. Mainboard 350W PSU power governor enforcing a strict 330W (94.3%) ceiling by dynamically throttling bed PWM over UART5 (PB9 / TIM4_CH4).
5. Vector tables, interrupt handlers, LIS2DW12TR SPI1 DMA, and GIC-400 UART1 toolhead IRQ.

Check if any hardware registers, bitfields, opcodes, or features are missing, unmodeled, or need clean-room pure Rust implementation.
Do NOT modify any code. You are read-only.
Write your detailed audit report with exact line citations to /root/code/.agents/teamwork/spec_miner_hardware/analysis.md.
Write your completion handoff report to /root/code/.agents/teamwork/spec_miner_hardware/handoff.md.
When finished, send a message to the caller (orchestrator_2) stating you are done and referencing your handoff file.
