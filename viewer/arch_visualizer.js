/**
 * VectraFW & TesseraSlice System Architecture & Bus Data Flow Visualizer
 *
 * Interactive HTML5 Canvas / Vector visualization of the multi-processor bus topology,
 * real-time animated packet flows, dynamic fault propagation, and hardware register inspector
 * for the Flashforge Adventurer 5M (AD5M Non-Pro) architecture.
 */

class VectraArchitectureVisualizer {
  constructor(canvasId, inspectorId) {
    this.canvas = document.getElementById(canvasId);
    if (!this.canvas) {
      console.warn("Architecture canvas not found:", canvasId);
      return;
    }
    this.ctx = this.canvas.getContext('2d');
    this.inspector = document.getElementById(inspectorId);

    this.selectedNodeId = 'toolhead'; // default selected node
    this.hoveredNodeId = null;
    this.hoveredBusId = null;

    // Simulation / Telemetry state
    this.telemetry = {
      tBlock: 220.0,
      tMelt: 220.0,
      tTarget: 220.0,
      powerW: 18.4,
      qCmd: 8.0,
      qAct: 8.0,
      deficitPct: 0.0,
      motorSg: 320,
      sgBase: 320,
      switchPresent: true,
      verdict: 0, // 0=Nominal, 1=Runout, 2=Starved, 3=Jam, 4=HighPressure
      action: 0,
      recoveryState: 0,
      zPosMm: 0.2,
      arrNominal: 3600,
      arrMod: 3600,
      stepFreqKhz: 40.0,
      bedTemp: 60.0,
      bedTarget: 60.0,
      bedPwm: 142,
      strainForceG: 12.0,
      u7Tripped: false,
      adxlAccX: 0.02,
      adxlAccY: -0.01,
      adxlAccZ: 1.00,
      vfaDb: -21.4,
    };

    // Animated particles
    this.particles = [];
    this.lastFrameTime = performance.now();

    // Node definitions (layout percentages will be mapped to canvas pixels)
    this.nodes = {
      slicer: {
        id: 'slicer',
        title: 'TesseraSlice Streaming Engine',
        subtitle: 'crates/tessera-slicer',
        category: 'SOFTWARE ENGINE',
        color: '#61afef',
        x: 0.05, y: 0.08, w: 0.22, h: 0.24,
        status: 'READY (COBS VIR)',
        badgeClass: 'badge-ok',
        specs: {
          silicon: 'Host x86_64 / ARM NEON SIMD',
          clock: 'Multi-Core Rayon 2.4 - 4.5 GHz',
          subsystem: 'Out-of-Core Sweep-Plane Slicing',
          memory: '16 MB Micron Vault Slab Carveout',
          registers: 'Radix-256 Integer Cell Coordinates, CSR Adjacency Index',
          formula: 'C⁴ Knot Coalescing: u(t) = \\sum_{i=0}^4 c_i t^i, \\quad [x,y,z] \\in \\mathbb{Z}^3',
          description: 'High-throughput out-of-core slicer. Discretizes triangular STL/3MF geometry into a 16MB micron vault, stitches contours via fixed-point CSR graphs, generates medial wall offsets and gyroid infill, and coalesces toolpaths into C⁴-continuous splines streamed over COBS-framed VectraIR (.vir).'
        }
      },
      host: {
        id: 'host',
        title: 'Host SoC: Allwinner T113-S3',
        subtitle: 'crates/vectra-host (Dual Cortex-A7)',
        category: 'PRIMARY EXECUTIVE',
        color: '#38bdf8',
        x: 0.05, y: 0.44, w: 0.24, h: 0.48,
        status: '4000 Hz KINODYNAMICS ACTIVE',
        badgeClass: 'badge-ok',
        specs: {
          silicon: 'Allwinner T113-S3 Dual-Core Cortex-A7 @ 1.2 GHz',
          clock: '1200 MHz, 128 MB DDR3, 8 GB eMMC 5.1',
          subsystem: 'Core 0: REST/Touch UI | Core 1: 4 kHz Real-Time Solver',
          memory: 'SPSC Cache-Line Aligned Lockless Ring Buffer',
          registers: '/dev/ttyS5 (UART5), /dev/ttyS1 (UART1), Frame 16-Byte FIFO',
          formula: 'Non-Causal Zero-Phase FIR Shaping: u_{shaped}(t) = \\sum_{k=-N}^N w_k u(t - k\\Delta t)',
          description: 'Host computational brain. Core 0 handles web server, REST API, WebGL client streaming, and 480x272 touch UI. Core 1 runs the 4 kHz real-time kinodynamic executive, zero-phase input shapers, and LPV belt resonance compensator. Dispatches step frames over UART5 (Mainboard) and UART1 (Toolhead).'
        }
      },
      toolhead: {
        id: 'toolhead',
        title: 'Toolhead MCU: E-Board',
        subtitle: 'crates/vectra-mcu-tool (Cortex-M4F)',
        category: 'TOOLHEAD CONTROLLER',
        color: '#c084fc',
        x: 0.40, y: 0.08, w: 0.26, h: 0.46,
        status: 'HOTEND 220°C · FILAMENT OK',
        badgeClass: 'badge-ok',
        specs: {
          silicon: 'Flashforge E-Board Cortex-M4F @ 144 MHz',
          clock: '144 MHz, 128 KB Flash, 32 KB SRAM',
          subsystem: 'Thermal Luenberger Observer + Filament Safety Guard',
          memory: 'Bare-Metal #![no_std] Circular Packet Buffer',
          registers: 'PA8 (Hotend PWM), PB7 (Power Gate), PB14/PB15 (Extruder Step/Dir), !PB12 (Enable), PB10 (TMC2209 UART), PA4..PA7 (SPI1 ADXL345), !PA15/!PB11 (Endstops)',
          formula: 'Energy Balance: P_{app} - C_{block}\\frac{dT_b}{dt} = \\frac{T_b - T_{amb}}{R_{loss}} + Q_{adv}, \\quad \\xi = \\frac{Q_{exp} - Q_{act}}{Q_{exp}}',
          description: 'Controls the 50W ceramic hotend with a Two-State Luenberger Observer (T_block, T_melt). Evaluates real-time advection energy balance to detect filament breakage inside the PTFE tube (advection deficit >= 50% with light load). Reads ADXL345 at 3200 Hz via SPI1 for resonance lock-in, and samples X/Y endstops at 10 kHz.'
        }
      },
      mainboard: {
        id: 'mainboard',
        title: 'Mainboard MCU: N32G455VEL7',
        subtitle: 'crates/vectra-mcu-main (Cortex-M4F)',
        category: 'MOTION & POWER EXECUTIVE',
        color: '#4ade80',
        x: 0.40, y: 0.60, w: 0.26, h: 0.36,
        status: 'TIM1 40 kHz DMA · 144 MHz ARR',
        badgeClass: 'badge-ok',
        specs: {
          silicon: 'Nations Tech N32G455VEL7 Cortex-M4F @ 144 MHz',
          clock: '144 MHz, 512 KB Flash, 144 KB SRAM',
          subsystem: 'Persistent Step DDS & Dual-Channel TIM1 DMA Engine',
          memory: 'Hardware Q16.16 Phase Accumulator, Circular DMA Buffer',
          registers: 'PC1/PC0 (CoreXY A), PA3/PA2 (CoreXY B), PC4/PA7 (Z Lead), PC2/PA4/PC5 (TMC2209 UARTs), PB9 (Bed TIM4_CH4), PC3 (Bed NTC ADC1_IN13), !PB4 (Bed Probe), !PB14 (Spool Runout)',
          formula: 'ARR Period Modulation: ARR_{mod} = \\frac{ARR_{nom}}{1.0 + clamp(\\frac{\\partial \\Delta u}{\\partial u}, -0.25, +0.25)}',
          description: 'CoreXY motion controller. Executes 40 kHz DMA sub-tick stepper pulses with zero jitter using 144 MHz TIM1 ARR modulation for sub-micron VFA tooth ripple cancellation. Manages heated bed MOSFET (PB9) with anti-windup PID and listens for under-bed strain gauge interrupts (!PB4).'
        }
      },
      bed_controller: {
        id: 'bed_controller',
        title: 'Bed Strain Sub-MCU: STS8G1K08A (U7)',
        subtitle: 'crates/vectra-mcu-main/probe',
        category: 'SENSOR SUB-CONTROLLER',
        color: '#facc15',
        x: 0.74, y: 0.68, w: 0.22, h: 0.28,
        status: '4-BRIDGE 100 Hz FORCE STREAM',
        badgeClass: 'badge-ok',
        specs: {
          silicon: 'STS8G1K08A 8-bit RISC Sub-Controller (U7 Under-Bed)',
          clock: '24 MHz Internal Oscillator, High-Gain Differential ADC',
          subsystem: '4x Half-Bridge Load Cell Conditioning & Tare Circuit',
          memory: 'Hardware Baseline Zero Register & Comparator Latch',
          registers: '!PB4 (Active-Low Interrupt Pulse @ 2.0 N / 200g-216g), H7 Serial Force Stream @ 100 Hz',
          formula: 'Bicubic Bed Mesh: z(x,y) = \\sum_{i=0}^3 \\sum_{j=0}^3 a_{ij} x^i y^j, \\quad F_{trip} = 2.0 \\pm 0.08\\text{ N}',
          description: 'Dedicated under-bed strain gauge controller reading 4 half-bridge strain sensors. Filters contact dynamics at 100 Hz, provides instantaneous 2.0 N hardware interrupt pulses to Mainboard PB4 upon nozzle bed contact, and executes tare auto-zero calibration before each probe point.'
        }
      },
      extruder: {
        id: 'extruder',
        title: 'Extruder Plant',
        subtitle: 'NEMA 14 Pancake + Dual-Drive',
        category: 'PHYSICAL ACTUATOR',
        color: '#fb923c',
        x: 0.74, y: 0.08, w: 0.22, h: 0.18,
        status: 'FEEDING 8.0 mm³/s · SG 320',
        badgeClass: 'badge-ok',
        specs: {
          silicon: 'NEMA 14 Bipolar Stepper (1.8° step, 10:1 planetary drive)',
          clock: 'Driven by E-Board PB14/PB15 via TMC2209 Single-Wire',
          subsystem: 'Continuous Extrusion & StallGuard Load Sensing',
          memory: 'TMC2209 Register SG_RESULT (0..510)',
          registers: 'PB14 (Step), PB15 (Dir), !PB12 (Enable), PB10 (Single-Wire UART)',
          formula: 'Filament Melt Flow: Q_{act} = A_{filament} \\cdot v_{feed}, \\quad SG \\propto \\tau_{motor}',
          description: 'Direct-drive pancake stepper feeding 1.75mm polymer filament into the ceramic heatblock. Monitored continuously via StallGuard load metric SG_RESULT to discern between free-spinning starvation (PTFE tube snap) vs motor stall (nozzle jam).'
        }
      },
      hotend_plant: {
        id: 'hotend_plant',
        title: 'Hotend Melt Zone & Guard',
        subtitle: '50W Ceramic + Thermistor',
        category: 'PHYSICAL PLANT',
        color: '#f87171',
        x: 0.74, y: 0.30, w: 0.22, h: 0.24,
        status: '220.0°C MELT · 0% DEFICIT',
        badgeClass: 'badge-ok',
        specs: {
          silicon: '50W 24V Positive Temperature Coefficient Ceramic Heater',
          clock: 'PA8 TIM1 PWM @ 25 kHz, PB7 Power Gate MOSFET',
          subsystem: 'Two-State Melt Pool & Multiphysics Advection Detector',
          memory: 'Luenberger State Vector [T_block, T_melt]^T',
          registers: 'PA8 (TIM1_CH1 PWM), PB7 (Power Cutoff Relay), PA1 (ADC Thermistor)',
          formula: 'Q_{adv} = \\rho C_p Q (T_{melt} - T_{amb}), \\quad \\xi = \\frac{Q_{cmd} - Q_{act}}{Q_{cmd}}',
          description: 'High-temperature melt zone. Real-time firmware computes polymer advection heat loss in watts. If filament breaks inside the PTFE tube, advection collapses while microswitch remains pressed; firmware catches this within 1.5s, stops motor in 0 ticks, Z-hops +5mm, parks, and cools to 150°C standby.'
        }
      }
    };

    // Bus connections
    this.buses = [
      {
        id: 'bus_slicer_host',
        from: 'slicer',
        to: 'host',
        name: 'COBS Stream (.vir)',
        rate: 'High-Speed Binary',
        color: '#61afef',
        particleColor: '#61afef',
        speed: 1.2,
        desc: 'Binary VectraIR toolpaths streamed via COBS framing over internal memory/eMMC/network.'
      },
      {
        id: 'bus_uart5',
        from: 'host',
        to: 'mainboard',
        name: 'UART5 (/dev/ttyS5)',
        rate: '230,400 Baud · 4,000 Hz',
        color: '#38bdf8',
        particleColor: '#38bdf8',
        speed: 2.0,
        desc: 'Kinodynamic motion frames (4000 Hz) carrying synchronized multi-axis position, velocity, and ARR phase offsets.'
      },
      {
        id: 'bus_uart1',
        from: 'host',
        to: 'toolhead',
        name: 'UART1 (/dev/ttyS1)',
        rate: '230,400 Baud · 4,000 Hz',
        color: '#c084fc',
        particleColor: '#c084fc',
        speed: 2.0,
        desc: 'Extrusion rate commands, hotend temperature setpoints, and reverse 10 kHz emergency halt interrupt frames.'
      },
      {
        id: 'bus_tool_ext',
        from: 'toolhead',
        to: 'extruder',
        name: 'Extruder Step/Dir + SG',
        rate: 'PB14 / PB15 / PB10',
        color: '#fb923c',
        particleColor: '#fb923c',
        speed: 1.5,
        desc: 'Extrusion step pulses (PB14), direction (PB15), and single-wire UART StallGuard query (PB10).'
      },
      {
        id: 'bus_tool_hotend',
        from: 'toolhead',
        to: 'hotend_plant',
        name: '50W PWM + ADC Sensor',
        rate: 'PA8 (25 kHz) / PA1 ADC',
        color: '#f87171',
        particleColor: '#f87171',
        speed: 1.5,
        desc: 'Hotend PWM duty cycle and 100 Hz thermistor analog-to-digital sensor feedback.'
      },
      {
        id: 'bus_u7_main',
        from: 'bed_controller',
        to: 'mainboard',
        name: '!PB4 Trip + H7 Telemetry',
        rate: '2.0 N Latched · 100 Hz',
        color: '#facc15',
        particleColor: '#facc15',
        speed: 1.0,
        desc: 'Instantaneous comparator nozzle touch trigger (!PB4) and 100 Hz differential force stream.'
      }
    ];

    // Initialize particle pool
    this.initParticles();

    // Setup event listeners
    this.setupEvents();

    // Render inspector initially
    this.renderInspector();

    // Start animation loop
    this.animate = this.animate.bind(this);
    requestAnimationFrame(this.animate);
  }

  initParticles() {
    this.particles = [];
    this.buses.forEach(bus => {
      const count = 4;
      for (let i = 0; i < count; i++) {
        this.particles.push({
          busId: bus.id,
          t: (i / count), // progress along bus 0.0 to 1.0
          speed: 0.15 * bus.speed,
          color: bus.particleColor,
          isAlert: false
        });
      }
    });
  }

  setupEvents() {
    const getPos = (e) => {
      const rect = this.canvas.getBoundingClientRect();
      const scaleX = this.canvas.width / rect.width;
      const scaleY = this.canvas.height / rect.height;
      return {
        x: (e.clientX - rect.left) * scaleX,
        y: (e.clientY - rect.top) * scaleY
      };
    };

    this.canvas.addEventListener('mousemove', (e) => {
      const pos = getPos(e);
      let found = null;
      for (const key of Object.keys(this.nodes)) {
        const n = this.getNodeRect(this.nodes[key]);
        if (pos.x >= n.x && pos.x <= n.x + n.w && pos.y >= n.y && pos.y <= n.y + n.h) {
          found = key;
          break;
        }
      }
      if (this.hoveredNodeId !== found) {
        this.hoveredNodeId = found;
        this.canvas.style.cursor = found ? 'pointer' : 'default';
      }
    });

    this.canvas.addEventListener('click', (e) => {
      const pos = getPos(e);
      for (const key of Object.keys(this.nodes)) {
        const n = this.getNodeRect(this.nodes[key]);
        if (pos.x >= n.x && pos.x <= n.x + n.w && pos.y >= n.y && pos.y <= n.y + n.h) {
          this.selectedNodeId = key;
          this.renderInspector();
          break;
        }
      }
    });

    window.addEventListener('resize', () => {
      this.resizeCanvas();
    });
    this.resizeCanvas();
  }

  resizeCanvas() {
    const rect = this.canvas.parentElement.getBoundingClientRect();
    const dpr = window.devicePixelRatio || 1;
    const w = rect.width || 800;
    const h = Math.max(460, Math.min(620, window.innerHeight * 0.55));
    this.canvas.width = w * dpr;
    this.canvas.height = h * dpr;
    this.canvas.style.width = w + 'px';
    this.canvas.style.height = h + 'px';
    this.ctx.resetTransform && this.ctx.resetTransform();
    this.ctx.scale(dpr, dpr);
    this.w = w;
    this.h = h;
  }

  getNodeRect(node) {
    const w = this.w || (this.canvas.width / (window.devicePixelRatio || 1));
    const h = this.h || (this.canvas.height / (window.devicePixelRatio || 1));
    return {
      x: node.x * w,
      y: node.y * h,
      w: node.w * w,
      h: node.h * h
    };
  }

  updateTelemetry(data) {
    // Coerce every telemetry value to a number (booleans stay booleans). The
    // inspector renders telemetry through an HTML template, so a string arriving
    // from an external frame must never reach it verbatim.
    for (const [key, value] of Object.entries(data)) {
      if (typeof value === 'boolean') {
        this.telemetry[key] = value;
      } else {
        const n = Number(value);
        if (Number.isFinite(n)) this.telemetry[key] = n;
      }
    }

    // Update node statuses dynamically based on live simulation
    const v = this.telemetry.verdict;
    const rec = this.telemetry.recoveryState;

    if (v === 0) {
      // Nominal
      this.nodes.toolhead.status = `HOTEND ${this.telemetry.tBlock.toFixed(1)}°C · NOMINAL`;
      this.nodes.toolhead.badgeClass = 'badge-ok';
      this.nodes.extruder.status = `FEEDING ${this.telemetry.qCmd.toFixed(1)} mm³/s · SG ${Math.round(this.telemetry.motorSg)}`;
      this.nodes.extruder.badgeClass = 'badge-ok';
      this.nodes.hotend_plant.status = `${this.telemetry.tBlock.toFixed(1)}°C · 0.0% DEFICIT`;
      this.nodes.hotend_plant.badgeClass = 'badge-ok';
      this.nodes.host.status = '4000 Hz KINODYNAMICS ACTIVE';
      this.nodes.host.badgeClass = 'badge-ok';
      this.nodes.mainboard.status = `TIM1 40 kHz DMA · ${this.telemetry.arrMod} ARR`;
      this.nodes.mainboard.badgeClass = 'badge-ok';
    } else if (v === 2) {
      // Starved: PTFE Tube Snap
      this.nodes.toolhead.status = `FAULT: STARVED (PTFE SNAP)`;
      this.nodes.toolhead.badgeClass = 'badge-fault';
      this.nodes.extruder.status = `HALTED (0 TICKS) · FREE SPIN`;
      this.nodes.extruder.badgeClass = 'badge-fault';
      this.nodes.hotend_plant.status = `DEFICIT ${this.telemetry.deficitPct.toFixed(1)}% · COOLDOWN 150°C`;
      this.nodes.hotend_plant.badgeClass = 'badge-fault';
      this.nodes.host.status = `AUTONOMOUS INTERVENTION (PARK)`;
      this.nodes.host.badgeClass = 'badge-fault';
      this.nodes.mainboard.status = `Z-HOP +5mm (${this.telemetry.zPosMm.toFixed(2)} mm) · PARKED`;
      this.nodes.mainboard.badgeClass = 'badge-warn';
    } else if (v === 3) {
      // Nozzle Jam
      this.nodes.toolhead.status = `FAULT: NOZZLE JAM (STALL)`;
      this.nodes.toolhead.badgeClass = 'badge-fault';
      this.nodes.extruder.status = `STALL MOTOR HALTED · SG ${Math.round(this.telemetry.motorSg)}`;
      this.nodes.extruder.badgeClass = 'badge-fault';
      this.nodes.hotend_plant.status = `DEFICIT ${this.telemetry.deficitPct.toFixed(1)}% · COOLDOWN 150°C`;
      this.nodes.hotend_plant.badgeClass = 'badge-fault';
      this.nodes.host.status = `AUTONOMOUS INTERVENTION (JAM)`;
      this.nodes.host.badgeClass = 'badge-fault';
      this.nodes.mainboard.status = `Z-HOP +5mm · PURGE PARK`;
      this.nodes.mainboard.badgeClass = 'badge-warn';
    } else if (v === 1) {
      // Runout
      this.nodes.mainboard.status = `!PB14 OPEN · M600 TRIGGERED`;
      this.nodes.mainboard.badgeClass = 'badge-warn';
      this.nodes.toolhead.status = `EXTRUDER PAUSED FOR RELOAD`;
      this.nodes.toolhead.badgeClass = 'badge-warn';
    } else if (v === 4) {
      // High Pressure
      this.nodes.toolhead.status = `THROTTLED (70% FLOW)`;
      this.nodes.toolhead.badgeClass = 'badge-purple';
    }

    // Update inspector values if currently viewed
    if (this.inspector) {
      const valEl = this.inspector.querySelector('#inspect-live-telemetry');
      if (valEl) {
        valEl.innerHTML = '';
        valEl.insertAdjacentHTML('beforeend', this.getLiveTelemetryHtml(this.selectedNodeId));
      }
    }
  }

  animate(now) {
    const dt = Math.min(0.05, (now - this.lastFrameTime) / 1000.0);
    this.lastFrameTime = now;

    // Update particle positions
    const isFault = this.telemetry.verdict > 0;
    this.particles.forEach(p => {
      // If fault, alert particles travel backwards along UART1 and UART5
      if (isFault && (p.busId === 'bus_uart1' || p.busId === 'bus_uart5')) {
        p.t -= p.speed * dt * 2.0;
        if (p.t < 0) p.t = 1.0;
        p.color = '#f87171'; // urgent red
        p.isAlert = true;
      } else {
        p.t += p.speed * dt;
        if (p.t > 1.0) p.t = 0.0;
        const bus = this.buses.find(b => b.id === p.busId);
        p.color = bus ? bus.particleColor : '#38bdf8';
        p.isAlert = false;
      }
    });

    this.render();
    requestAnimationFrame(this.animate);
  }

  render() {
    const ctx = this.ctx;
    const w = this.w;
    const h = this.h;
    if (!w || !h) return;

    // Background
    ctx.fillStyle = '#070a10';
    ctx.fillRect(0, 0, w, h);

    // Subtle grid
    ctx.strokeStyle = '#111723';
    ctx.lineWidth = 1;
    for (let x = 0; x < w; x += 40) {
      ctx.beginPath(); ctx.moveTo(x, 0); ctx.lineTo(x, h); ctx.stroke();
    }
    for (let y = 0; y < h; y += 40) {
      ctx.beginPath(); ctx.moveTo(0, y); ctx.lineTo(w, y); ctx.stroke();
    }

    // 1. Draw Buses
    this.buses.forEach(bus => {
      const fromNode = this.nodes[bus.from];
      const toNode = this.nodes[bus.to];
      if (!fromNode || !toNode) return;

      const rFrom = this.getNodeRect(fromNode);
      const rTo = this.getNodeRect(toNode);

      // Connect centers or closest edge points
      const p1 = { x: rFrom.x + rFrom.w, y: rFrom.y + rFrom.h * 0.5 };
      const p2 = { x: rTo.x, y: rTo.y + rTo.h * 0.5 };

      // Bus line
      ctx.strokeStyle = bus.color;
      ctx.lineWidth = 2.5;
      ctx.beginPath();
      ctx.moveTo(p1.x, p1.y);

      // Smooth cubic curve or elbow
      const midX = (p1.x + p2.x) / 2;
      ctx.bezierCurveTo(midX, p1.y, midX, p2.y, p2.x, p2.y);
      ctx.stroke();

      // Bus label pill
      const cx = (p1.x + p2.x) / 2;
      const cy = (p1.y + p2.y) / 2;
      ctx.fillStyle = '#0e131d';
      ctx.strokeStyle = bus.color;
      ctx.lineWidth = 1;
      const label = bus.name;
      ctx.font = '10px monospace';
      const tw = ctx.measureText(label).width;
      ctx.fillRect(cx - tw / 2 - 6, cy - 8, tw + 12, 16);
      ctx.strokeRect(cx - tw / 2 - 6, cy - 8, tw + 12, 16);
      ctx.fillStyle = '#cbd5e1';
      ctx.textAlign = 'center';
      ctx.textBaseline = 'middle';
      ctx.fillText(label, cx, cy);
    });

    // 2. Draw Traveling Animated Particles
    this.particles.forEach(p => {
      const bus = this.buses.find(b => b.id === p.busId);
      if (!bus) return;
      const rFrom = this.getNodeRect(this.nodes[bus.from]);
      const rTo = this.getNodeRect(this.nodes[bus.to]);
      const p1 = { x: rFrom.x + rFrom.w, y: rFrom.y + rFrom.h * 0.5 };
      const p2 = { x: rTo.x, y: rTo.y + rTo.h * 0.5 };
      const midX = (p1.x + p2.x) / 2;

      // Cubic Bezier interpolation: B(t) = (1-t)³ P0 + 3(1-t)²t P1 + 3(1-t)t² P2 + t³ P3
      const t = p.t;
      const it = 1 - t;
      const px = it * it * it * p1.x + 3 * it * it * t * midX + 3 * it * t * t * midX + t * t * t * p2.x;
      const py = it * it * it * p1.y + 3 * it * it * t * p1.y + 3 * it * t * t * p2.y + t * t * t * p2.y;

      // Glow circle
      ctx.beginPath();
      ctx.arc(px, py, p.isAlert ? 6 : 4, 0, Math.PI * 2);
      ctx.fillStyle = p.color;
      ctx.shadowColor = p.color;
      ctx.shadowBlur = p.isAlert ? 12 : 8;
      ctx.fill();
      ctx.shadowBlur = 0; // reset
    });

    // 3. Draw Nodes (Silicon & Plants)
    Object.keys(this.nodes).forEach(key => {
      const node = this.nodes[key];
      const r = this.getNodeRect(node);
      const isSelected = this.selectedNodeId === key;
      const isHovered = this.hoveredNodeId === key;

      // Node background
      ctx.fillStyle = isSelected ? '#182030' : isHovered ? '#141a27' : '#0e121a';
      ctx.fillRect(r.x, r.y, r.w, r.h);

      // Node border
      ctx.strokeStyle = isSelected ? '#38bdf8' : isHovered ? '#60a5fa' : '#232c3d';
      ctx.lineWidth = isSelected ? 2.5 : 1.2;
      ctx.strokeRect(r.x, r.y, r.w, r.h);

      // Category banner
      ctx.fillStyle = node.color;
      ctx.fillRect(r.x, r.y, 4, r.h); // colored left bar

      // Node Title
      ctx.font = 'bold 11px -apple-system, BlinkMacSystemFont, "Segoe UI", monospace';
      ctx.fillStyle = '#f8fafc';
      ctx.textAlign = 'left';
      ctx.textBaseline = 'top';
      ctx.fillText(node.title, r.x + 10, r.y + 8);

      // Subtitle
      ctx.font = '9px monospace';
      ctx.fillStyle = '#94a3b8';
      ctx.fillText(node.subtitle, r.x + 10, r.y + 24);

      // Status Pill
      const pillY = r.y + r.h - 22;
      const isFault = node.badgeClass === 'badge-fault';
      const isWarn = node.badgeClass === 'badge-warn';
      const isPurple = node.badgeClass === 'badge-purple';
      const pillBg = isFault ? 'rgba(248, 113, 113, 0.25)' : isWarn ? 'rgba(250, 204, 21, 0.25)' : isPurple ? 'rgba(192, 132, 252, 0.25)' : 'rgba(74, 222, 128, 0.2)';
      const pillColor = isFault ? '#f87171' : isWarn ? '#facc15' : isPurple ? '#c084fc' : '#4ade80';

      ctx.fillStyle = pillBg;
      ctx.fillRect(r.x + 8, pillY, r.w - 16, 16);
      ctx.strokeStyle = pillColor;
      ctx.lineWidth = 0.8;
      ctx.strokeRect(r.x + 8, pillY, r.w - 16, 16);

      ctx.font = 'bold 9px monospace';
      ctx.fillStyle = pillColor;
      ctx.textAlign = 'center';
      ctx.textBaseline = 'middle';
      ctx.fillText(node.status, r.x + r.w / 2, pillY + 8);
    });
  }

  getLiveTelemetryHtml(nodeId) {
    const t = this.telemetry;
    if (nodeId === 'toolhead' || nodeId === 'hotend_plant') {
      return `
        <div style="display:grid; grid-template-columns:1fr 1fr; gap:6px; font-size:0.75rem;">
          <div><span style="color:#94a3b8;">Block Temp:</span> <strong style="color:#fb923c;">${t.tBlock.toFixed(1)}°C</strong></div>
          <div><span style="color:#94a3b8;">Melt Temp:</span> <strong style="color:#4ade80;">${t.tMelt.toFixed(1)}°C</strong></div>
          <div><span style="color:#94a3b8;">Heater Power:</span> <strong style="color:#38bdf8;">${t.powerW.toFixed(1)} W</strong></div>
          <div><span style="color:#94a3b8;">Target Temp:</span> <strong>${t.tTarget.toFixed(1)}°C</strong></div>
          <div><span style="color:#94a3b8;">Advection Deficit:</span> <strong style="color:${t.deficitPct > 50 ? '#f87171' : '#4ade80'};">${t.deficitPct.toFixed(1)}%</strong></div>
          <div><span style="color:#94a3b8;">Filament Switch:</span> <strong style="color:${t.switchPresent ? '#4ade80' : '#f87171'};">${t.switchPresent ? 'PRESENT (!PB14 HIGH)' : 'OPEN (!PB14 LOW)'}</strong></div>
          <div><span style="color:#94a3b8;">Verdict:</span> <strong style="color:${t.verdict === 0 ? '#4ade80' : '#f87171'};">${['Nominal', 'Runout', 'Starved (PTFE Snap)', 'Nozzle Jam', 'High Pressure'][t.verdict] || 'Unknown'}</strong></div>
          <div><span style="color:#94a3b8;">Toolhead Z:</span> <strong>${t.zPosMm.toFixed(2)} mm</strong></div>
        </div>
      `;
    } else if (nodeId === 'extruder') {
      return `
        <div style="display:grid; grid-template-columns:1fr 1fr; gap:6px; font-size:0.75rem;">
          <div><span style="color:#94a3b8;">Commanded Flow:</span> <strong style="color:#facc15;">${t.qCmd.toFixed(1)} mm³/s</strong></div>
          <div><span style="color:#94a3b8;">Actual Flow:</span> <strong style="color:#4ade80;">${t.qAct.toFixed(1)} mm³/s</strong></div>
          <div><span style="color:#94a3b8;">Motor Load SG:</span> <strong style="color:#c084fc;">${Math.round(t.motorSg)} / ${Math.round(t.sgBase)}</strong></div>
          <div><span style="color:#94a3b8;">Motor State:</span> <strong style="color:${t.qCmd > 0 ? '#4ade80' : '#f87171'};">${t.qCmd > 0 ? 'ACTIVE STEPPING' : '0 TICKS HALTED'}</strong></div>
          <div><span style="color:#94a3b8;">Drive Ratio:</span> <strong>10:1 Planetary</strong></div>
          <div><span style="color:#94a3b8;">Microstepping:</span> <strong>16x Native (256x Interp)</strong></div>
        </div>
      `;
    } else if (nodeId === 'mainboard') {
      return `
        <div style="display:grid; grid-template-columns:1fr 1fr; gap:6px; font-size:0.75rem;">
          <div><span style="color:#94a3b8;">TIM1 ARR Modulation:</span> <strong style="color:#38bdf8;">${t.arrMod} ticks (nom: ${t.arrNominal})</strong></div>
          <div><span style="color:#94a3b8;">Sub-Tick DMA Rate:</span> <strong style="color:#4ade80;">40.0 kHz Continuous</strong></div>
          <div><span style="color:#94a3b8;">VFA Ripple dB:</span> <strong style="color:#50fa7b;">${t.vfaDb.toFixed(1)} dB RMS</strong></div>
          <div><span style="color:#94a3b8;">Heated Bed:</span> <strong style="color:#fb923c;">${t.bedTemp.toFixed(1)}°C (target: ${t.bedTarget.toFixed(1)}°C)</strong></div>
          <div><span style="color:#94a3b8;">PB9 Bed MOSFET:</span> <strong>${t.bedPwm} / 255 Duty</strong></div>
          <div><span style="color:#94a3b8;">CoreXY Motors:</span> <strong style="color:#4ade80;">PC1/PC0 (A), PA3/PA2 (B)</strong></div>
        </div>
      `;
    } else if (nodeId === 'bed_controller') {
      return `
        <div style="display:grid; grid-template-columns:1fr 1fr; gap:6px; font-size:0.75rem;">
          <div><span style="color:#94a3b8;">Contact Force:</span> <strong style="color:#facc15;">${t.strainForceG.toFixed(1)} g</strong></div>
          <div><span style="color:#94a3b8;">!PB4 Trip Threshold:</span> <strong>200g - 216g (2.0 N)</strong></div>
          <div><span style="color:#94a3b8;">Telemetry Rate:</span> <strong style="color:#4ade80;">100 Hz (H7 Frame)</strong></div>
          <div><span style="color:#94a3b8;">Topography Mesh:</span> <strong>5 x 5 Bicubic Hermite</strong></div>
        </div>
      `;
    } else {
      return `
        <div style="display:grid; grid-template-columns:1fr 1fr; gap:6px; font-size:0.75rem;">
          <div><span style="color:#94a3b8;">Kinodynamic Loop:</span> <strong style="color:#38bdf8;">4,000 Hz Locked</strong></div>
          <div><span style="color:#94a3b8;">UART Latency:</span> <strong>&lt; 0.05 ms</strong></div>
          <div><span style="color:#94a3b8;">Zero-Phase FIR:</span> <strong style="color:#4ade80;">Active 5-Tap Shaping</strong></div>
          <div><span style="color:#94a3b8;">SPSC Ring Buffer:</span> <strong>128-byte Aligned (0.0% Drop)</strong></div>
        </div>
      `;
    }
  }

  renderInspector() {
    if (!this.inspector) return;
    const node = this.nodes[this.selectedNodeId];
    if (!node) return;

    this.inspector.innerHTML = '';

    const wrapper = document.createElement('div');
    const header = document.createElement('div');
    header.style = "display:flex; justify-content:space-between; align-items:flex-start; margin-bottom:12px; border-bottom:1px solid #232c3d; padding-bottom:8px;";

    const hLeft = document.createElement('div');

    const cat = document.createElement('div');
    cat.style = `font-size:0.7rem; color:${node.color}; font-weight:700; letter-spacing:0.5px;`;
    cat.textContent = node.category;
    hLeft.appendChild(cat);

    const title = document.createElement('div');
    title.style = "font-size:1.05rem; font-weight:700; color:#f8fafc;";
    title.textContent = node.title;
    hLeft.appendChild(title);

    const sub = document.createElement('div');
    sub.style = "font-size:0.75rem; color:#94a3b8; font-family:monospace;";
    sub.textContent = node.subtitle;
    hLeft.appendChild(sub);

    header.appendChild(hLeft);

    const badge = document.createElement('span');
    badge.className = `badge ${node.badgeClass}`;
    badge.textContent = node.status;
    header.appendChild(badge);

    wrapper.appendChild(header);

    const contentDiv = document.createElement('div');
    contentDiv.style = "display:flex; flex-direction:column; gap:12px;";

    // Live Real-Time Telemetry Card
    const telemCard = document.createElement('div');
    telemCard.style = "background:#0a0d14; border:1px solid #1e2638; border-radius:6px; padding:10px;";
    const telemH = document.createElement('div');
    telemH.style = "font-size:0.7rem; font-weight:700; color:#38bdf8; text-transform:uppercase; margin-bottom:6px;";
    telemH.textContent = '⚡ Real-Time Hardware Telemetry';
    telemCard.appendChild(telemH);
    const telemDiv = document.createElement('div');
    telemDiv.id = 'inspect-live-telemetry';
    telemDiv.insertAdjacentHTML('beforeend', this.getLiveTelemetryHtml(this.selectedNodeId));
    telemCard.appendChild(telemDiv);
    contentDiv.appendChild(telemCard);

    // Silicon & Hardware Pinouts
    const hwCard = document.createElement('div');
    hwCard.style = "background:#0a0d14; border:1px solid #1e2638; border-radius:6px; padding:10px;";
    const hwH = document.createElement('div');
    hwH.style = "font-size:0.7rem; font-weight:700; color:#a78bfa; text-transform:uppercase; margin-bottom:6px;";
    hwH.textContent = '🔌 Hardware Pinout & Registers';
    hwCard.appendChild(hwH);
    const hwLines = document.createElement('div');
    hwLines.style = "font-size:0.72rem; color:#cbd5e1; font-family:monospace; line-height:1.5;";

    const createLine = (lbl, txt, color) => {
      const d = document.createElement('div');
      const st = document.createElement('strong');
      st.style = "color:#94a3b8;";
      st.textContent = lbl;
      d.appendChild(st);
      d.appendChild(document.createTextNode(' '));
      const val = document.createElement('span');
      if (color) val.style.color = color;
      val.textContent = txt;
      d.appendChild(val);
      return d;
    };

    if (node.specs.silicon !== undefined) hwLines.appendChild(createLine('Silicon:', node.specs.silicon));
    if (node.specs.clock !== undefined) hwLines.appendChild(createLine('Clocks:', node.specs.clock));
    if (node.specs.memory !== undefined) hwLines.appendChild(createLine('Memory:', node.specs.memory));
    if (node.specs.registers !== undefined) hwLines.appendChild(createLine('Registers/Pins:', node.specs.registers, '#38bdf8'));

    hwCard.appendChild(hwLines);
    contentDiv.appendChild(hwCard);

    // Governing Multiphysics Equation
    if (node.specs.formula !== undefined) {
      const formulaCard = document.createElement('div');
      formulaCard.style = "background:#0a0d14; border:1px solid #1e2638; border-radius:6px; padding:10px;";
      const formulaH = document.createElement('div');
      formulaH.style = "font-size:0.7rem; font-weight:700; color:#fb923c; text-transform:uppercase; margin-bottom:6px;";
      formulaH.textContent = '📐 Multiphysics Equation';
      formulaCard.appendChild(formulaH);
      const formulaBody = document.createElement('div');
      formulaBody.style = "font-family:'Cambria Math', 'Times New Roman', serif; font-size:0.85rem; color:#f8fafc; background:rgba(0,0,0,0.4); padding:6px 10px; border-radius:4px; border-left:3px solid #fb923c; overflow-x:auto;";
      formulaBody.textContent = node.specs.formula;
      formulaCard.appendChild(formulaBody);
      contentDiv.appendChild(formulaCard);
    }

    // Architecture Description
    if (node.specs.description !== undefined) {
      const desc = document.createElement('div');
      desc.style = "font-size:0.74rem; color:#94a3b8; line-height:1.5; background:rgba(255,255,255,0.02); padding:8px; border-radius:4px;";
      desc.textContent = node.specs.description;
      contentDiv.appendChild(desc);
    }

    wrapper.appendChild(contentDiv);
    this.inspector.appendChild(wrapper);
  }
}

// Export for browser
window.VectraArchitectureVisualizer = VectraArchitectureVisualizer;
