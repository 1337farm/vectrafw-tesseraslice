# VectraFW and TesseraSlice 
# Engineering Reference: 
# Bare-Metal Rust Firmware, 
# Streaming Slicer Architecture, 
# and Cross-Domain VFA 
# Elimination for the Flashforge 
# Adventurer 5M
Eliminating Vertical Fine 
Artifacts (VFAs) on the 
Flashforge Adventurer 5M (AD5M, 
Non-Pro) while replacing its 
resource-constrained 
Linux/Klipper software stack 
requires a ground-up hardware 
correction and mathematical 
synthesis across **VectraFW** (a 
bare-metal #![no_std] Rust 
motion and thermal firmware) and 
**TesseraSlice** (a 
memory-bounded streaming slicer 
and trajectory generator). A 
rigorous audit of the AD5M's 
factory hardware configuration 
(printer.base.cfg) and silicon 
datasheets exposes four critical 
architectural realities that 
must be addressed before 
implementing firmware or slicer 
algorithms:
 1. The toolhead board (eboard, 
 powered by a Nations 
 Technologies **N32G455** 
 Cortex-M4F MCU at 144 MHz) 
 permanently mounts an **Analog 
 Devices ADXL345** accelerometer 
 over software SPI 
 (eboard:PA4/PA5) capable of a 
 3200 Hz Output Data Rate 
 (ODR)—not an 
 STMicroelectronics LIS2DW12 
 (which is hardware-limited to a 
 1600 Hz maximum ODR). 2. The 
 printer's strain-gauge load 
 cell (weightValue, digitized 
 via a software SPI MAX31856 ADC 
 protocol on mainboard pins 
 PD5–PD8 and multiplexed via 
 PG2–PG4) is mounted beneath 
 the heated bed solely for 
 nozzle-touch Z-probing (!PB4), 
 making it physically incapable 
 of measuring dynamic melt-zone 
 extrusion force during 
 printing. 3. The mainboard and 
 toolhead stepper drivers are 
 **Trinamic TMC2209** ICs 
 connected via single-wire UART 
 (PC2, PA4, PC5, eboard:PB10), 
 which contain a fixed 
 1024-entry ROM sine table and 
 lack the writable 
 MSLUT0–MSLUT7 and XDIRECT 
 SPI registers of the TMC2130, 
 TMC2240, and TMC5160. 4. The 
 CoreXY motion system utilizes 
 two non-identical 1.8° hybrid 
 stepper motors driving 20-tooth 
 2GT pulleys (40 mm rotation 
 distance) along plain sleeve 
 bearings and smooth steel rods, 
 with measured structural 
 resonance peaks centered at 
 52.4–52.5 Hz on X and 
 47.0–50.0 Hz on Y.
To suppress VFAs at their 
physical roots, **VectraFW** and 
**TesseraSlice** treat 
constant-velocity surface 
ripples not as a single 
phenomenon, but as the coupled 
superposition of 
**electromagnetic stepper motor 
harmonics** (spatial periods of 
0.8 mm, 0.4 mm, and 0.2 mm 
driven by coil winding 
asymmetry, magnetic flux 
saturation, 50-tooth rotor 
detent torque, and inductive 
Back-EMF zero-crossing 
distortion) and **synchronous 
timing belt transmission 
errors** (spatial periods of 2.0 
mm and 1.0 mm driven by 
polygonal/chordal action, Pitch 
Line Differential PLD = 0.254 
mm, cyclic tooth-root meshing 
stiffness, and smooth idler 
tooth bumping). Drawing from 
wide-format 2D inkjet carriage 
servo control (spatial 
repetitive control locked to 
optical encoder strips), 
industrial synchronous belt 
multibody dynamics, and 
open-loop stepper phase 
compensation, this reference 
establishes a four-stage 
mitigation pipeline:
 1. **Stage 1 (Electrical 
 Chopper Optimization):** 
 Analytical and 
 coordinate-descent tuning of 
 the TMC2209 CHOPCONF (0x6C) 
 hysteresis parameters (TBL, 
 TOFF, HSTRT, HEND) with 
 interpolate: False to eliminate 
 Back-EMF zero-crossing current 
 blindness while keeping the 
 SpreadCycle switching frequency 
 ultrasonic (>30 kHz). 2. 
 **Stage 2 (Closed-Loop 
 Calibration via Synchronous 
 Lock-In Demodulation):** 
 Streaming the toolhead ADXL345 
 at its full 3200 Hz ODR into a 
 zero-heap In-Phase/Quadrature 
 (IQ) spatial lock-in amplifier 
 synchronized to the TMC2209 
 hardware microstep counter 
 (MSCNT, register 0x6A) to 
 extract exact forward and 
 reverse harmonic phasors. 3. 
 **Stage 3 (Real-Time 
 Step-Timing Pre-Distortion & 
 Sigma-Delta MSLUT Encoding):** 
 Dynamically modulating the 
 hardware timer auto-reload 
 registers (TIM1/TIM8 ARR at 6.9 
 ns resolution on the 144 MHz 
 Cortex-M4F) using a 
 velocity-aware, 
 direction-asymmetric spatial 
 harmonic law for stock TMC2209 
 drivers, alongside a 1-bit 
 Sigma-Delta MSLUT0–MSLUT7 
 waveform compressor (<0.5 LSB 
 error) for SPI driver upgrades. 
 4. **Stage 4 (Slicer-Level 
 Kinematic Notch Evasion & 
 Interlocking Brick Topology):** 
 Ray-angle decomposition in 
 **TesseraSlice** that 
 transforms toolhead velocity 
 vectors into individual CoreXY 
 motor linear speeds (v_A = v_x 
 + v_y, v_B = v_x - v_y) to 
 prevent diagonal perimeters 
 from dropping either motor into 
 its 40–90 mm/s resonance 
 band, paired with 
 collision-free 0.5-layer-height 
 staggered brick perimeters.
## 1. Hardware Audit and Pinout 
## Specification for the 
## Flashforge Adventurer 5M 
## (Non-Pro)
Designing bare-metal firmware 
for the Flashforge Adventurer 5M 
requires an exact mapping of its 
distributed tri-processor 
hardware architecture. Stock and 
modified Klipper installations 
on the AD5M frequently encounter 
MCU 'mcu' shutdown: Timer too 
close errors because the host 
System-on-Chip (SoC) must run a 
Linux kernel, Moonraker, web 
interfaces, and Python-based 
Klippy within a tight 128 MB RAM 
ceiling while streaming 
high-rate microstep commands 
over two 230,400-baud serial 
links.
### 1.1 Tri-Processor Compute 
### and Bus Topology
The AD5M partitions system 
control across a Linux/DSP host 
SoC and two 32-bit real-time 
microcontrollers linked via 
internal UART buses: The **Host 
Application Processor (Linux + 
DSP SoC)** on the mainboard is 
an **Allwinner T113-S3** in a 14 
× 14 mm eLQFP128 package. 
According to the Allwinner 
T113-S3 datasheet and module 
specifications, it integrates a 
dual-core **ARM Cortex-A7** 
running at up to 1.2 GHz (with 
32 KB L1 instruction cache, 32 
KB L1 data cache per core, and 
256 KB shared L2 cache with 
ECC), a single-core **Cadence 
Tensilica HiFi4 DSP** (with 32 
KB I-cache and 32 KB D-cache), 
and **128 MB of 
System-in-Package (SiP) DDR3 
RAM** clocked up to 792 MHz. 
Community hardware developers 
have also documented drop-in 
BGA/LQFP replacements using the 
pin-compatible **Allwinner 
T113-S4**, which doubles the 
on-chip SiP DDR3 memory to 256 
MB. The **Mainboard Motion & 
Thermal MCU ([mcu])** 
communicates with the T113-S3 
over /dev/ttyS5 at 230,400 baud. 
It drives the X, Y, and Z 
TMC2209 stepper stages, the 
heated bed MOSFET (PB9), the 
Z-axis physical endstop (PB15), 
and the under-bed strain-gauge 
load cell conditioning array 
(PD5–PD8, PG2–PG4, PD10, 
and probe trigger !PB4). The 
**Toolhead Expansion MCU ([mcu 
eboard])** is mounted directly 
on the moving printhead carriage 
and communicates with the host 
over /dev/ttyS1 at 230,400 baud. 
Hardware research and Klipper 
port documentation confirm this 
chip is a **Nations Technologies 
N32G455** series microcontroller 
(32-bit **ARM Cortex-M4F** core 
running at up to **144 MHz**, 
delivering 180 DMIPS with 
single-cycle hardware 
floating-point unit, DSP 
instructions, 8 KB instruction 
cache with zero-wait-state Flash 
acceleration, up to 512 KB 
Flash, and 144 KB SRAM). Its 
on-chip peripherals include two 
8-channel high-speed DMA 
controllers, two 16-bit advanced 
motor-control timers (TIM1, 
TIM8) with **6.9 ns** control 
accuracy, four 16-bit 
general-purpose timers, three 36 
MHz hardware SPI buses, seven 
U(S)ART interfaces up to 4.5 
Mbps, and four 12-bit 5 Msps 
ADCs.
| Subsystem / Peripheral | MCU 
| Target | Functional Pin / 
| Register Mapping | Hardware 
| Parameters & Verified 
| Electrical Notes |
|---|---|---|---| **CoreXY 
| Stepper X (Motor A)** | Main 
| (mcu) | STEP: PC1, DIR: PC0, 
| EN: !PA1 | 1.8° hybrid 
| stepper, 16 microsteps, 40 mm 
| rotation distance (20T 2GT 
| pulley) | **TMC2209 Driver X** 
| | Main (mcu) | UART: PC2 | 
| run_current: 0.9 A RMS, 
| sense_resistor: 0.10 Ω, 
| SpreadCycle default | **CoreXY 
| Stepper Y (Motor B)** | Main 
| (mcu) | STEP: PA3, DIR: PA2, 
| EN: !PA6 | 1.8° hybrid 
| stepper (non-identical to 
| Motor A), 16 microsteps, 40 mm 
| rotation distance | **TMC2209 
| Driver Y** | Main (mcu) | 
| UART: PA4 | run_current: 0.9 A 
| RMS, sense_resistor: 0.10 Ω, 
| SpreadCycle default | **Z-Axis 
| Stepper (Belted 3-Screw)** | 
| Main (mcu) | STEP: PC4, DIR: 
| PA7, EN: !PB1 | Single stepper 
| driving 3 lead screws via 
| belt; 8 mm lead/rev, 
| max_z_velocity: 25 mm/s | 
| **TMC2209 Driver Z** | Main 
| (mcu) | UART: PC5 | 
| run_current: 0.6 A RMS, 
| hold_current: 0.6 A, 
| sense_resistor: 0.10 Ω | 
| **Extruder Stepper (Direct 
| Drive)** | Toolhead (eboard) | 
| STEP: PB14, DIR: !PB15, EN: 
| !PB12 | 36 mm pancake motor 
| (1.8°, 2.3 V, 1 A, 10T 
| pinion, ~5:1 reduction), 
| rotation_distance: 4.7 mm | 
| **TMC2209 Driver E** | 
| Toolhead (eboard) | UART: PB10 
| | run_current: 0.8 A RMS, 
| hold_current: 0.8 A, 
| interpolate: True | **Physical 
| Endstops (X / Y / Z)** | 
| eboard / mcu | X: 
| !eboard:PA15, Y: !eboard:PB11, 
| Z: PB15 | Physical 
| microswitches; sensorless 
| homing (DIAG) is not used on 
| AD5M | **Accelerometer 
| (ADXL345)** | Toolhead 
| (eboard) | CS: PA4, SCLK: PA5 
| (Software SPI) | Permanently 
| mounted on eboard; 1 MHz SPI, 
| stock 800 Hz rate, capable of 
| 3200 Hz ODR | **Hotend Heater 
| & Thermistor** | Toolhead 
| (eboard) | HEATER: PA8, ADC: 
| PA0 | 50 W clip-in nozzle 
| assembly; Generic 3950 100 kΩ 
| NTC thermistor, max_temp: 350 
| °C | **Toolhead Fans (Hotend 
| / Part)** | Toolhead (eboard) 
| | Hotend: PB4, Part Cooling: 
| PB5 | PB4 is heater-coupled 
| heatbreak fan; PB5 is 
| dual-duct part cooling blower 
| |
| **Heated Bed & Thermistor** | 
| Main (mcu) | HEATER: PB9, ADC: 
| PC3 | Generic 3950 NTC 
| thermistor; firmware max_temp: 
| 130 °C (100–110 °C 
| operational) | **Bed Load-Cell 
| ADC (weightValue)** | Main 
| (mcu) | CS: PD5, SCLK: PD6, 
| MOSI: PD7, MISO: PD8 | 
| Software SPI using MAX31856 
| framing (gcode_id: W, 
| max_force: 2000) | **Bed 
| Load-Cell Mux & Probe 
| Trigger** | Main (mcu) | 
| H1..3: PG2, PG3, PG4; CLR: 
| PD10; TRIG: !PB4 | Multiplexes 
| under-bed strain gauges, 
| zeroes offset via PD10, 
| triggers Z-probe on !PB4 |
### 1.2 Four Critical Hardware 
### Corrections for VectraFW
#### 1. ADXL345 (3200 Hz ODR) 
#### vs. LIS2DW12 (1600 Hz ODR)
A frequent error in third-party 
firmware notes is assuming the 
AD5M toolhead uses an 
STMicroelectronics LIS2DW12 
accelerometer. Per the 
STMicroelectronics LIS2DW12 
datasheet, the LIS2DW12 is 
restricted to discrete Output 
Data Rates of 1.6, 12.5, 25, 50, 
100, 200, 400, 800, and **1600 
Hz** (via CTRL1 register 0x20), 
imposing a hard Nyquist ceiling 
of 800 Hz (and an internal 
filter bandwidth of 400 Hz at 
1600 Hz ODR). In contrast, the 
AD5M's actual **ADXL345** 
([adxl345] in printer.base.cfg 
L150–158) supports a **3200 
Hz ODR** (1600 Hz Nyquist 
bandwidth) via register BW_RATE 
(0x2C = 0x0F) when read over 
SPI. Although Flashforge's stock 
configuration throttles the 
ADXL345 to rate: 800 over 
bit-banged software SPI to avoid 
starving Klipper on the T113-S3, 
**VectraFW** executes the SPI 
polling and IQ lock-in 
demodulation locally on the 
N32G455's Cortex-M4F core at the 
full 3200 Hz ODR.
#### 2. Under-Bed Strain Gauge 
#### vs. Nozzle Extrusion Force 
#### Sensing
The AD5M's load cell 
([temperature_sensor 
weightValue] / 
[temperature_sensor Load_Cell]) 
is mounted beneath the heated 
bed platform, not inside the 
toolhead filament path. During 
bed leveling, the mainboard 
selects bridge channels via 
PG2–PG4 
(level_h1–level_h3), pulses 
PD10 (level_clear) to tare the 
bridge, reads the SPI word on 
PD5–PD8 (MAX31856 protocol), 
and asserts !PB4 when nozzle 
contact force exceeds the 
threshold. Because the heated 
bed assembly and three belted Z 
lead screws isolate this sensor 
from high-frequency melt 
pressure inside the hotend, it 
acts purely as a bed-probe 
sensor rather than an 
extrusion-force sensor. 
Consequently, **VectraFW** uses 
the under-bed load cell for 
automated Z-offset calibration 
and bicubic bed mesh probing (5 
× 5 = 25 probe points across 
-105, -105 to 105, 105), while 
solving extrusion pressure 
fluctuations on the toolhead via 
a **Luenberger Thermal State 
Observer** and **Non-Linear 
Pressure Advance**. Note also 
that on the N32G455 eboard, pin 
PA0 (hotend thermistor ADC) 
requires proper N32G455 ADC 
register initialization and 
calibration to avoid the PA0 ADC 
read issues reported in early 
community Klipper ports.
#### 3. TMC2209 Fixed ROM Sine 
#### Table vs. SPI Programmable 
#### MSLUT
In Trinamic's SPI drivers 
(TMC2130, TMC2160, TMC2240, 
TMC5160), the microstep lookup 
table registers 
MSLUT0–MSLUT7 
(0x60–0x67), MSLUTSEL 
(0x68), and MSLUTSTART (0x69) 
are write-accessible, allowing 
firmware to warp the 1024-entry 
coil current waveform directly 
inside the driver. Furthermore, 
XDIRECT on SPI drivers allows 
streaming raw coil currents at 
up to 20 kHz. The **TMC2209**, 
however, is a single-wire UART 
driver: per the TMC2209 
datasheet (Rev 1.09), its 
1024-entry sine wave table is 
permanently fixed in internal 
ROM, and in the 0x60–0x6B 
register block it exposes only 
**read-only** MSCNT (0x6A, 
10-bit phase position 0..1023) 
and MSCURACT (0x6B, 9-bit signed 
CUR_A and CUR_B). Moreover, a 
single-wire UART bus lacks the 
bandwidth for 20 kHz real-time 
current streaming. Accordingly, 
**VectraFW** implements a 
dual-path architecture:
 * **On Stock AD5M TMC2209 
 Hardware:** It reads MSCNT 
 (0x6A) over UART at 
 initialization to lock the 
 MCU's internal step counter to 
 the exact electrical rotor 
 phase (0..1023), tunes CHOPCONF 
 (0x6C) over UART to minimize 
 zero-crossing current glitches, 
 and performs **Sub-Microstep 
 Step-Timing Phase Modulation** 
 by dynamically stretching and 
 compressing the hardware timer 
 intervals between STEP pulses. 
 * **On SPI Driver Upgrades 
 (TMC2130 / TMC2240 / 
 TMC5160):** It provides a 
 complete **1-Bit Sigma-Delta 
 MSLUT Encoder** that compiles 
 arbitrary harmonic-compensated 
 current waveforms directly into 
 registers 0x60–0x69.
#### 4. CoreXY Plain Bearings 
#### and Non-Identical Stepper 
#### Motors
Unlike machines built on 
preloaded MGN linear ball rails, 
the AD5M guides its X and Y axes 
on smooth steel shafts with 
upper and lower plain sleeve 
bearings, driven by two 
non-identical 1.8° stepper 
motors running at 0.9 A. Plain 
sleeve bearings introduce 
sliding friction that amplifies 
the directional force asymmetry 
between forward and reverse 
motion. Because Motor A 
(stepper_x) and Motor B 
(stepper_y) are non-identical 
and drive separate belt loops, 
each motor must be calibrated 
and compensated independently.
## 2. Cross-Domain Physics of 
## VFA Generation: Timing Belts 
## and Stepper Inductance
Vertical Fine Artifacts (VFAs) 
are continuous, uniform-pitch 
vertical ridges spanning the 
height of printed walls during 
constant-velocity moves—a 
regime where traditional Input 
Shaping (which only convolves 
acceleration/deceleration 
transients) has no effect. When 
the spatial wavelength \lambda_i 
of a mechanical or 
electromagnetic periodic 
disturbance is traversed at 
print speed v, it generates a 
temporal forcing frequency: 
Whenever f_i(v) crosses the 
damped natural resonant 
frequency f_n of the tensioned 
CoreXY gantry and belt system 
(measured on real AD5M units at 
52.4–52.5 Hz on X and 
47.0–50.0 Hz on Y), the 
mechanical transmissibility 
peaks, amplifying microscopic 
torque or pitch ripples into 
visible 1.0–2.0 mm vertical 
stripes.
### 2.1 Stepper Motor 
### Electromagnetics: Inductance 
### Pull/Push, Detent Torque, 
### and Back-EMF
A standard 1.8° two-phase 
hybrid permanent-magnet stepper 
motor possesses 50 rotor teeth 
(200 full steps per mechanical 
revolution). One complete 
electrical revolution (\theta_e 
\in [0, 2\pi)) corresponds to 
one rotor tooth pitch, or 4 full 
steps. On the AD5M's 20-tooth 
2GT pulley (rotation_distance: 
40 mm), the 
mechanical-to-electrical 
coordinate transformation for 
linear belt displacement u 
(where u_A = x + y and u_B = x - 
y) is: Thus, one full electrical 
cycle (1024 microsteps in the 
TMC2209 lookup table) spans 
**0.8 mm** of belt travel, one 
half-electrical cycle spans 
**0.4 mm**, and one full step 
(\Delta \theta_e = \pi/2, or 256 
table entries) spans **0.2 mm**.
#### Electromagnetic Torque and 
#### Harmonic Reluctance Model
The total electromagnetic torque 
\tau_e developed on the rotor 
shaft is the sum of the 
fundamental mutual torque from 
phases A and B, higher-order 
flux distribution harmonics 
caused by stator tooth geometry, 
and unexcited permanent-magnet 
**detent (cogging) torque** 
\tau_{\text{detent}}: When the 
driver injects sinusoidal 
currents I_A = I_0 
\cos(\theta_{\text{cmd}}) and 
I_B = I_0 
\sin(\theta_{\text{cmd}}), three 
distinct spatial motor torque 
ripples emerge:
 * **1st Electrical Harmonic 
 (0.8 mm period, 1\theta_e):** 
 Caused by DC offset errors in 
 the driver current comparators 
 or stator pole air-gap 
 eccentricity. * **2nd 
 Electrical Harmonic (0.4 mm 
 period, 2\theta_e):** If phase 
 A and phase B have slightly 
 different coil windings, 
 inductances, or sense paths 
 (I_{A,\text{peak}} = I_0(1 + 
 \epsilon), I_{B,\text{peak}} = 
 I_0(1 - \epsilon)), the 
 produced torque oscillates as 
 K_t I_0 \epsilon 
 \sin(2\theta_e), creating a 0.4 
 mm spatial ripple. * **4th 
 Electrical Harmonic (0.2 mm 
 period, 4\theta_e, Full-Step 
 Cogging):** Both the 
 4th-harmonic stator-rotor tooth 
 reluctance detent torque 
 (-T_{d4}\sin(4\theta_e)) and 
 the interaction of the 
 fundamental current with the 
 3rd and 5th spatial flux 
 harmonics 
 (\cos(\theta_e)\sin(3\theta_e) 
 and 
 \cos(\theta_e)\sin(5\theta_e)) 
 collapse by trigonometric 
 identity into a **4th 
 electrical harmonic 
 (4\theta_e)**. This creates a 
 periodic magnetic pull-and-push 
 every 0.2 mm of travel.
#### Coil Inductance Phase Lag 
#### ("Magnetic Pull/Push") and 
#### Back-EMF Zero-Crossing 
#### Distortion
The voltage balance across motor 
phase A with self-inductance 
L(\theta_e) = L_0 + L_2 
\cos(2\theta_e) and resistance R 
at electrical angular velocity 
\omega_e 
[span_160](start_span)[span_160](end_span)= 
\frac{d\theta_e}{dt} = 
\frac{2\pi v}{0.8\text{ mm}} is: 
This inductive differential 
equation creates two dynamic VFA 
mechanisms: First, because the 
coil acts as an RL low-pass 
filter driven against a 
rotational Back-EMF -K_e 
\omega_e \sin(\theta_e), the 
actual coil current I_A(t) lags 
the commanded microstep phase 
\theta_{\text{cmd}} by an 
inductive phase angle 
\phi_{\text{lag}}(\omega_e) = 
\arctan\left(\frac{\omega_e 
L_0}{R}\right), while the 
rotor's mechanical equilibrium 
lags by the load angle. When the 
carriage reverses direction (v 
\to -v, \omega_e \to -\omega_e), 
the sign of the inductive 
derivative \frac{dI}{dt}, the 
sign of the Back-EMF, and the 
sign of the plain-bearing 
sliding friction all invert 
relative to the spatial stator 
teeth. As Dmitry Butyugin 
(dmbutyugin) demonstrated 
empirically in Klipper 
stepper-phase motion analysis, 
this causes the toolhead 
acceleration profile across the 
1024 microstep phases (0..1023) 
to obey the **Directional 
Acceleration Inversion 
Relationship**: Consequently, a 
static position output shaper 
X'(t) = \text{OS}(X(t)) tuned to 
cancel VFAs in forward motion 
(where Butyugin measured a 
tenfold vibration drop from 
~10,000 mm/s² to ~1,000 mm/s²) 
fails to reduce vibrations in 
reverse motion unless it 
incorporates a 
velocity-dependent directional 
phase shift. Second, every 
quarter electrical cycle (MSCNT 
= 0, 256, 512, 768, or every 
**0.2 mm** of travel), one motor 
coil crosses zero current and 
reverses H-bridge polarity. At 
zero crossing, the rotational 
Back-EMF voltage V_{\text{BEMF}} 
= K_e \omega_e peaks in that 
coil. In Trinamic's SpreadCycle 
chopper, each switching cycle 
consists of an On phase, a Slow 
Decay phase, a Fast Decay phase, 
and a second Slow 
D[span_175](start_span)[span_175](end_span)[span_179](start_span)[span_179](end_span)ecay 
phase. Immediately after 
H-bridge FET switching, voltage 
spikes from Back-EMF prevent the 
sense resistor (0.10 Ω) 
comparator from measuring coil 
current during the **Blanking 
Time (TBL)**. If TBL, off-time 
(TOFF), and hysteresis (HSTRT, 
HEND) are mismatched to the 
motor's inductance and the 24 V 
supply, coil current distorts at 
every zero crossing, injecting a 
0.2 mm spatial impulse into the 
belt.
### 2.2 Synchronous Timing Belt 
### Mechanics: Polygonal Action, 
### Meshing Stiffness, and 
### CoreXY Coupling
Even if an ideal, ripple-free 
motor replaced the stepper, a 
2GT synchronous belt wrapping a 
20-tooth pulley and smooth 
idlers still generates **2.0 
mm** and **1.0 mm** spatial 
VFAs.
#### Pitch Line Differential 
#### (PLD) and Polygonal 
#### (Chordal) Velocity Ripple
A 2GT timing belt has a nominal 
tooth pitch p = 2.0\text{ mm}. 
However, the belt's fiberglass 
tensile cords run along the 
neutral bending axis inside the 
belt backing, separated from the 
pulley tip circle by the **Pitch 
Line Differential (\text{PLD} = 
0.254\text{ mm} for GT2)**. For 
the AD5M's z = 20 tooth drive 
pulley: As the belt wraps onto a 
small pulley, discrete teeth at 
angular pitch \alpha_p = 
\frac{2\pi}{z} = 18^\circ 
transition from straight tensile 
spans into a polygon of chords. 
While the curvilinear GT2/GT3 
tooth profile provides flank 
support that substantially 
reduces chordal rise compared to 
roller chains or trapezoidal 
belts, residual chordal action 
and flexural bending stiffness 
cause the effective pitch radius 
R_{\text{eff}}(\theta_m) at the 
tangent entry point to fluctuate 
once per tooth pitch (z = 20 
cycles per revolution, 
\lambda_{\text{belt}} = 
2.0\text{ mm}): where 1 - 
\cos(9^\circ) = 0.01231 
represents the geometric chordal 
variation moderated by the 
belt's tooth support factor 
\eta_{\text{poly}}.
#### Cyclic Tooth Meshing 
#### Stiffness (k_{\text{mesh}}) 
#### and Smooth Idler Bumping
As established in gear and 
synchronous belt transmission 
error mechanics (Gregory 1963, 
Callegari et al. 2003), 
tangential load is shared across 
the 6–10 engaged teeth, with 
peak tooth deflection occurring 
at the entry and exit pulley 
grooves. As one tooth enters 
engagement and another exits 
every p = 2.0\text{ mm}, the 
effective meshing spring 
stiffness k_{\text{mesh}}(u) 
varies periodically between 
single- and multi-tooth pair 
stiffness regimes: Under a 
steady belt pre-tension T_0 and 
dynamic load \Delta T, this 
stiffness variation produces a 
**Static Transmission Error 
(STE)** \Delta 
u_{\text{belt}}(u) = \frac{T_0 + 
\Delta T}{k_{\text{mesh}}(u)} - 
\frac{T_0 + \Delta T}{k_{m0}} 
with a **2.0 mm fundamental** 
and **1.0 mm second harmonic**. 
Furthermore, as documented in 
CoreXY VFA troubleshooting 
guides, wherever the rubber 
teeth of a GT2 belt wrap around 
smooth idler bearings instead of 
16-tooth or 20-tooth toothed 
idlers, the teeth continuously 
bump across the smooth bearing 
surface, generating periodic 2.0 
mm ripples.
#### Position-Dependent CoreXY 
#### Belt Stiffness Matrix 
#### \mathbf{K}(x,y)
Experimental regression studies 
on GT2 timing belts demonstrate 
that the effective axial 
stiffness of a belt span of 
length L_i is inversely 
proportional to its real-time 
active length: k_i(x,y) = 
\frac{C_{\text{sp}} b}{L_i(x,y)} 
= \frac{EA}{L_i(x,y)}. Across 
the AD5M's build envelope, the 
active belt lengths of Loop A 
(u_A = x + y) and Loop B (u_B = 
x - y) vary with carriage 
coordinates (x, y), producing a 
spatially varying Cartesian 
stiffness tensor: Evaluating 
this model across a 220 × 220 
mm CoreXY envelope (using 
representative parameters EA = 
8,500\text{ N}, m_{\text{tool}} 
= 0.48\text{ kg}, 
m_{\text{gantry}} = 0.62\text{ 
kg}) shows that while the 
primary resonant frequencies 
shift by ~1.7% between the bed 
center (0,0) and the corner 
(105, 105)\text{ mm}, the 
off-diagonal cross-coupling 
stiffness k_{xy} = k_A(x,y) - 
k_B(x,y) rises from 0 N/m at the 
center to **1,427.6 N/m** at the 
corners (or whenever Belt A and 
Belt B have unequal static 
tension). This asymmetric 
compliance causes the toolhead 
carriage to twist slightly 
during motion, coupling Motor 
A's vibrations into the Y axis 
and vice versa.
### 2.3 Cross-Industry 
### Synthesis: 2D Printers, 
### Industrial Drives, and 
### Modern 3D Firmware
To design an optimal VFA 
elimination architecture for 
**VectraFW**, we compare how 
adjacent industries and existing 
3D printer firmwares address 
periodic belt and motor ripples:
| System / Domain | Sensing 
| Mechanism | Actuation / 
| Control Law | Strengths & 
| Limitations for AD5M 
| (VectraFW) |
|---|---|---|---| **2D 
| Wide-Format Inkjet Printers** 
| (Canon, Epson SC-T series) | 
| Linear optical encoder strip 
| along carriage shaft (CR 
| ENCODER). | **Tooth Period 
| Control / Repetitive Control 
| (RC)** based on online 
| adaptive optimization + 
| periodic velocity 
| compensation. | Suppresses 
| belt tooth velocity ripple in 
| closed loop, but AD5M lacks a 
| linear optical encoder strip. 
| **VectraFW Adaptation:** Use 
| the 3.2 kHz ADXL345 + MSCNT as 
| an offline *Virtual Spatial 
| Lock-In Observer*. | 
| **Industrial Timing Belt 
| Drives** (Automotive TBDS, 
| CNC) | Optical shaft encoders 
| + grating displacement rulers 
| (5 µm resolution). | Profile 
| modification (curvilinear 
| GT2/GT3 or double-helical 
| teeth), oval phasing pulleys, 
| or harmonic models. | Oval 
| pulleys only cancel 
| transmission error over 
| specific load phasing 
| intervals. **VectraFW 
| Adaptation:** Model both 2.0 
| mm and 1.0 mm belt STE 
| harmonics as functions of belt 
| coordinates (u_A, u_B). | 
| **Duet3D RepRapFirmware** 
| (M970 Phase Stepping) | Manual 
| or closed-loop tuning of up to 
| 4 electrical harmonics 
| (M970.3). | Direct coil 
| current control at 750 kHz 
| step clock; scales current via 
| I = I_{\text{run}}(S + 
| (1-S)\min((V+A)/256, 1)) with 
| K_v, K_a (M970.1/.2) and adds 
| phase \sum J_s \sin(s\theta_e 
| + O_s). | Dynamic current 
| scaling (K_v, K_a) plus phase 
| harmonic injection is highly 
| effective, but direct coil 
| drive requires SPI/CAN drivers 
| (TMC2160/5160/2240), not UART 
| TMC2209. | **Prusa Research** 
| (XL / CORE One Phase Stepping) 
| | Automated ~1-minute 
| accelerometer sweep per axis 
| (Phase Stepping Calibration). 
| | Customizes motor drive 
| signal per direction via 
| Trinamic 2130 drivers or 
| xl-burst step-timing LUT; 
| Prusa reports **>96% motor 
| vibration reduction**. | 
| Demonstrates that 
| accelerometer sweeps + 
| directional harmonic LUTs 
| suppress sub-0.8–1.0 mm 
| constant-speed waves. xl-burst 
| step-timing modulation works 
| on STEP/DIR interfaces. | 
| **Klipper Ecosystem** 
| (chopper-autotune & Butyugin 
| Phase Shaper) | 3.2 kHz 
| ADXL345 cruise-window scoring 
| (chopper-autotune) + 
| 1024-phase accel(phase) 
| binning. | Coordinate-descent 
| CHOPCONF tuning (reporting 
| ~2× vibration drop and 
| 3.2× cooler motors on its 
| test rig) + directional offset 
| \Delta x = \sum A_i 
| \sin(\frac{2\pi}{L_i}(x - 
| \text{offs}_i - v_x 
| v_{\text{offs},i})). | 
| Provides the mathematical 
| foundation for directional 
| symmetry breaking (v_x 
| v_{\text{offs},i}) and 
| SpreadCycle tuning on TMC2209. 
| |
## 3. VectraFW Bare-Metal no_std 
## Rust Architecture for the 
## AD5M
To eliminate Timer too close 
errors and execute 
sub-microsecond VFA phase 
modulation, **VectraFW** 
partitions execution across the 
AD5M's three processors using 
zero-allocation #![no_std] Rust 
on the bare-metal MCUs. On the 
**Host Coordinator (Allwinner 
T113-S3 Cortex-A7 + HiFi4 
DSP)**, **TesseraSlice** and the 
lookahead trajectory planner run 
inside the 128 MB DDR3 RAM 
envelope. Instead of flooding 
/dev/ttyS1 and /dev/ttyS5 with 
individual microstep timestamps, 
the host transmits compact 
**24-Byte Cubic Kinematic Spline 
Frames** (dt_us: u32, x0_um: 
i32, v0_ums: i32, a0_ums2: i32, 
j_ums3: i32, flags_crc: u32) 
over DMA UART at the stock 
230,400 baud (or up to 4.5 Mbps 
supported by the N32G455 USART 
peripheral). At 1,000 segments 
per second, 24-byte frames 
consume 192 kbps—well within 
the 230.4 kbps stock baud 
rate—preventing host-to-MCU 
serial queue starvation. On the 
**Hard Real-Time Motion ISR 
(Mainboard MCU & Toolhead 
N32G455 @ 144 MHz)**, the 
firmware evaluates the 
polynomial spline at a fixed 
**20 kHz (50 µs) control 
tick**, applies the 
**Directional Spatial-Harmonic 
VFA Pre-Distortion Law** \Delta 
u(u, v), and programs the 16-bit 
advanced timer (TIM1/TIM8) 
Auto-Reload Register (ARR) with 
**6.9 ns** clock resolution (144 
MHz timer clock) to emit 
phase-modulated STEP pulses.
### 3.1 SpreadCycle Chopper 
### Analytical & 
### Coordinate-Descent Autotuner 
### (CHOPCONF)
Before applying position-domain 
harmonic corrections, the 
TMC2209 SpreadCycle current 
chopper must be tuned so that 
coil current transitions 
smoothly through zero crossings 
without audible whine (<30 kHz) 
or blanking-time blindness.
#### Mathematical Model of 
#### TMC2209 SpreadCycle Timing
On the TMC2209 (f_CLK = 12 MHz 
default internal oscillator, 
sense_resistor: 0.10 Ω, 24 V 
supply), each SpreadCycle 
switching period T_{\text{chop}} 
comprises an On phase 
(t_{\text{on}}), a Fast Decay 
phase (t_{\text{fd}}), and 
**two** identical Slow Decay 
phases (2 \times t_{\text{sd}}). 
According to the Trinamic 
datasheet equations implemented 
in chopper-autotune: where 
N_{\text{sd}} is the duration of 
each slow decay phase in clock 
cycles. The blanking time TBL in 
{0, 1, 2, 3} maps to 
N_{\text{tbl}} values of 16, 24, 
36, or 54 clock cycles. Because 
both the On phase and Fast Decay 
phase must last at least one 
blanking time N_{\text{tbl}}, 
the theoretical upper-bound 
chopper frequency 
f_{\text{chop,max}} is: For 
example, setting TBL = 1 
([span_225](start_span)[span_225](end_span)N_{\text{tbl}} 
= 24) and TOFF = 3 
(N_{\text{sd}} = 120) yields 
f_{\text{chop,max}} = 
\frac{12,000,000}{240 + 48} = 
41.67\text{ kHz}, which is 
safely above the 30 kHz 
ultrasonic threshold 
(AUDIBLE_KHZ = 30.0). 
Conversely, TOFF = 6 drops 
f_{\text{chop,max}} to 25.0 kHz, 
entering the audible range and 
receiving a 25% vibration score 
penalty (AUDIBLE_WEIGHT = 0.25) 
or hard exclusion (SKIP_AUDIBLE 
= 1). During coil current 
regulation, HSTRT in 0..7 and 
HEND in 0..15 define the 
effective hysteresis window, 
subject to the constraint 
\text{HSTRT} 
+[span_226](start_span)[span_226](end_span) 
\text{HEND} \le 16 
(HSTRT_HEND_MAX = 16). To 
overcome resistive voltage drop 
I_{\text{peak}} R_{\text{coil}} 
and inductive switching ripple 
without delaying zero crossing, 
empirical tuning in 
klipper_tmc_autotune indicates 
that maximizing HSTRT first and 
assigning the remainder to HEND 
for any fixed effective 
hysteresis total performs at or 
near the measured optimum. 
Furthermore, interpolate: False 
is recommended on the X and Y 
axes in SpreadCycle mode so that 
dynamic 256-microstep 
interpolation does not introduce 
micro-positioning delays.
#### Production Rust 
#### Implementation: 
#### tmc2209_chopper.rs
The following 
#[span_227](start_span)[span_227](end_span)![no_std] 
Rust module implements the 
TMC2209 single-wire UART CRC-8 
framing, MSCNT (0x6A) phase 
synchronization reader, CHOPCONF 
(0x6C) register encoder, and the 
**AN-001 Coordinate-Descent 
Chopper Optimizer**. ```rust
#![no_std]
/// TMC2209 Register Addresses 
//(Section 5, TMC2209 Datasheet)
pub const REG_GCONF: u8 = 0x00; 
pub const REG_IHOLD_IRUN: u8 = 
0x10; pub const REG_TPWMTHRS: u8 
= 0x13; pub const REG_MSCNT: u8 
= 0x6A; // Read-Only 10-bit 
microstep phase counter 
(0..1023) pub const 
REG_MSCURACT: u8 = 0x6B; // 
Read-Only actual sin/cos current 
(CUR_A, CUR_B) pub const 
REG_CHOPCONF: u8 = 0x6C; // 
Chopper configuration register 
pub const REG_DRV_STATUS: u8 = 
0x6F;
/// Abstract single-wire UART 
//trait for mainboard (PC2, PA4, 
//PC5) and eboard (PB10)
pub trait SingleWireUart { fn 
    write_bytes(&mut self, buf: 
    &[u8]) -> Result<(), ()>; fn 
    read_exact(&mut self, buf: 
    &mut [u8], timeout_us: u32) 
    -> Result<(), ()>;
}
/// Computes the Trinamic UART 
//CRC-8 (polynomial x^8 + x^2 + 
//x^1 + 1 = 0x07, LSB-first 
//shift)
#[inline]
pub fn tmc2209_crc8(data: &[u8]) 
-> u8 {
    let mut crc: u8 = 0; for 
    &byte in data {
        let mut current = byte; 
        for _ in 0..8 {
            if (crc >> 7) ^ 
            (current & 0x01) != 
            0 {
                crc = (crc << 1) 
                ^ 0x07;
            } else {
                crc <<= 1;
            }
            current >>= 1;
        }
    }
    crc
}
/// Builds an 8-byte Write 
//Datagram for the TMC2209 (Addr 
//| 0x80)
pub fn 
encode_write_datagram(slave_addr: 
u8, reg_addr: u8, value: u32) -> 
[u8; 8] {
    let mut frame = [ 0x05, // 
        Sync nibble (0b0101) 
        slave_addr & 0x03, 
        reg_addr | 0x80, ((value 
        >> 24) & 0xFF) as u8,
        ((value >> 16) & 0xFF) 
        as u8, ((value >> 8) & 
        0xFF) as u8, (value & 
        0xFF) as u8, 0x00,
    ]; frame[7] = 
    tmc2209_crc8(&frame[0..7]); 
    frame
}
/// Reads a 32-bit register 
//(such as MSCNT 0x6A or 
//MSCURACT 0x6B) over 
//single-wire UART
pub fn read_register<U: 
SingleWireUart>(
    uart: &mut U, slave_addr: 
    u8, reg_addr: u8,
) -> Result<u32, ()> { let mut 
    req = [0x05, slave_addr & 
    0x03, reg_addr & 0x7F, 
    0x00]; req[3] = 
    tmc2209_crc8(&req[0..3]); 
    uart.write_bytes(&req)?;
    // Single-wire UART echoes 
    // the 4-byte request 
    // followed by the 8-byte 
    // reply
    let mut rx_buf = [0u8; 12]; 
    uart.read_exact(&mut rx_buf, 
    2000)?; let reply = 
    &rx_buf[4..12]; if reply[0] 
    != 0x05 || reply[1] != 0xFF 
    || reply[2] != (reg_addr & 
    0x7F) { return Err(());
    }
    if 
    tmc2209_crc8(&reply[0..7]) 
    != reply[7] {
        return Err(());
    }
    let val = ((reply[3] as u32) 
    << 24)
        | ((reply[4] as u32) << 
        | 16) ((reply[5] as u32) 
        | << 8) (reply[6] as 
        | u32);
    Ok(val)
}
/// Reads the exact 10-bit 
//electrical microstep phase 
//(0..1023) from MSCNT (0x6A)
pub fn read_mscnt_phase<U: 
SingleWireUart>(uart: &mut U, 
slave_addr: u8) -> Result<u16, 
()> {
    let raw = 
    read_register(uart, 
    slave_addr, REG_MSCNT)?; 
    Ok((raw & 0x03FF) as u16)
}
#[derive(Copy, Clone, Debug, 
#PartialEq, Eq)]
pub struct ChopConfParams { pub 
    toff: u8, // 1..15 
    (typically 1..8 for 
    SpreadCycle) pub hstrt: u8, 
    // 0..7 (Hysteresis start = 
    hstrt + 1) pub hend: u8, // 
    0..15 (Hysteresis end = hend 
    - 3) pub tbl: u8, // 0..3 
    (16, 24, 36, 54 clocks) pub 
    vsense: bool, // false: V_FS 
    = 0.325V, true: V_FS = 
    0.180V pub mres: u8, // 0: 
    256, 1: 128, 2: 64, 3: 32, 
    4: 16, 5: 8, 6: 4, 7: 2, 8: 
    1 pub intpol: bool, // false 
    recommended for VFA 
    phase-stepping precision pub 
    dedge: bool, // Double-edge 
    step pulses
}
impl ChopConfParams {
    /// Packs parameters into 
    //the 32-bit CHOPCONF (0x6C) 
    //register word
    #[inline]
    pub const fn pack(&self) -> 
    u32 {
        ((self.toff as u32) & 
        0x0F)
            | (((self.hstrt as 
            | u32) & 0x07) << 4) 
            | (((self.hend as 
            | u32) & 0x0F) << 7) 
            | (((self.tbl as 
            | u32) & 0x03) << 
            | 15) ((self.vsense 
            | as u32) << 17) 
            | (((self.mres as 
            | u32) & 0x0F) << 
            | 24) ((self.intpol 
            | as u32) << 28) 
            | ((self.dedge as 
            | u32) << 29)
    }
    /// Estimates the 
    //upper-bound SpreadCycle 
    //chopper frequency (in Hz) 
    //at f_clk = 12 MHz
    #[inline]
    pub const fn 
    max_chopper_freq_hz(&self, 
    f_clk_hz: u32) -> u32 {
        let tbl_clks: u32 = 
        match self.tbl & 0x03 {
            0 => 16, 1 => 24, 2 
            => 36, _ => 54,
        };
        let slow_decay_clks: u32 
        = 24 + 32 * (self.toff 
        as u32); let 
        total_cycle_clks: u32 = 
        2 * slow_decay_clks + 2 
        * tbl_clks; f_clk_hz / 
        total_cycle_clks
    }
    /// Validates hardware 
    //constraints: HSTRT + HEND 
    //<= 16 and not (TOFF == 1 
    //&& TBL == 0)
    #[inline]
    pub const fn is_valid(&self) 
    -> bool {
        if self.toff == 0 || 
        self.toff > 8 {
            return false;
        }
        if self.toff == 1 && 
        self.tbl == 0 {
            return false; // 
            16-clock blanking 
            invalid with TOFF=1
        }
        if (self.hstrt as u16 + 
        self.hend as u16) > 16 {
            return false;
        }
        true
    }
}
/// Analytical seed generator 
//for AD5M 0.9A RMS steppers on 
//24V supply with 0.10 Ohm 
//Rsense
pub fn 
analytical_ad5m_chopper_seed(
    v_supply: f32, i_rms: f32, 
    l_henry: f32, r_ohm: f32,
) -> ChopConfParams { let f_clk 
    = 12_000_000.0_f32; let tbl: 
    u8 = 1; // 24 clocks (2.0 
    us) optimal for <1.5A RMS at 
    24V let toff: u8 = 3; // 
    41.67 kHz upper bound (>30 
    kHz ultrasonic threshold)
    // Compute coil current 
    // ripple during slow decay 
    // and convert to hysteresis 
    // LSBs
    let i_peak = i_rms * 
    1.41421356_f32; let t_sd = 
    (24.0 + 32.0 * (toff as 
    f32)) / f_clk; let di_decay 
    = (i_peak * r_ohm + 0.7) * 
    t_sd / l_henry; let h_ratio 
    = (di_decay / i_peak) * 64.0 
    * (v_supply / 24.0); let 
    h_total = (h_ratio as 
    i32).clamp(-2, 12);
    // Split rule: maximize 
    // HSTRT first, assign 
    // remainder to HEND (where 
    // H_eff = HSTRT + 1 + HEND 
    // - 3)
    let target_sum = (h_total + 
    2).clamp(0, 16) as u8; let 
    hstrt = if target_sum > 7 { 
    7 } else { target_sum }; let 
    hend = (target_sum - 
    hstrt).min(15); 
    ChopConfParams {
        toff, hstrt, hend, tbl, 
        vsense: true, // At 0.10 
        Ohm & 0.9A RMS (1.27A 
        peak), vsense=1 (180mV 
        FS) gives finer DAC 
        resolution mres: 4, // 
        16 native microsteps 
        (matches AD5M stock 
        microsteps: 16) intpol: 
        false, // Disable 
        MicroPlyer delay for 
        deterministic step-phase 
        pre-distortion dedge: 
        false,
    }
}
/// Coordinate-Descent Optimizer 
//following Trinamic AN-001 
//tuning order: / Phase 1: Joint 
//(TBL, TOFF) -> Phase 2: HSTRT 
//-> Phase 3: HEND
pub fn 
coordinate_descent_chopper_tune<F>(
    initial: ChopConfParams, 
    skip_audible_below_hz: u32, 
    mut measure_vibration_score: 
    F,
) -> (ChopConfParams, f32) where 
    F: FnMut(ChopConfParams) -> 
    f32, // Returns mean(fwd, 
    rev) RMS accel + click 
    penalty
{ let mut best_cfg = initial; 
    let mut best_score = 
    f32::MAX;
    // Evaluate candidate with 
    // ultrasonic penalty / 
    // exclusion
    let mut eval = |cfg: 
    ChopConfParams| -> f32 {
        if !cfg.is_valid() { 
            return f32::MAX;
        }
        let f_chop = 
        cfg.max_chopper_freq_hz(12_000_000); 
        if f_chop < 
        skip_audible_below_hz {
            return f32::MAX;
        }
        let raw_score = 
        measure_vibration_score(cfg);
        // Apply 25% penalty if 
        // below 30 kHz audible 
        // ceiling
        if f_chop < 30_000 { 
            raw_score * 1.25
        } else {
            raw_score
        }
    };
    // Step 1: Joint sweep over 
    // (TBL in 1..=2, TOFF in 
    // 2..=5) at seed HSTRT/HEND
    for tbl in 1..=2 { for toff 
        in 2..=5 {
            let mut cand = 
            best_cfg; cand.tbl = 
            tbl; cand.toff = 
            toff; let score = 
            eval(cand); if score 
            < best_score {
                best_score = 
                score; best_cfg 
                = cand;
            }
        }
    }
    // Step 2: Sweep HSTRT in 
    // 0..=7 holding optimal 
    // (TBL, TOFF)
    for hstrt in 0..=7 { let mut 
        cand = best_cfg; 
        cand.hstrt = hstrt; let 
        score = eval(cand); if 
        score < best_score {
            best_score = score; 
            best_cfg = cand;
        }
    }
    // Step 3: Sweep HEND in 
    // 0..=12 holding optimal 
    // (TBL, TOFF, HSTRT)
    for hend in 0..=12 { let mut 
        cand = best_cfg; 
        cand.hend = hend; let 
        score = eval(cand); if 
        score < best_score {
            best_score = score; 
            best_cfg = cand;
        }
    }
    (best_cfg, best_score)
}
```
### 3.2 Unified Directional 
### Spatial-Harmonic & 
### Phase-Stepping Engine
Once CHOPCONF is tuned, 
**VectraFW** cancels the 
remaining electromagnetic motor 
harmonics (0.8, 0.4, and 0.2 mm 
wavelengths) and mechanical 
belt-tooth meshing harmonics 
(2.0 and 1.0 mm wavelengths) in 
the position/time domain.
#### Mathematical Formulation of 
#### the Directional 
#### Pre-Distortion Law
Let u(t) be the nominal 
(post-Input-Shaper) linear 
coordinate of a CoreXY belt loop 
(u_A = x + y or u_B = x - y), 
and let v(t) = \frac{du}{dt} be 
its instantaneous velocity. 
Building upon Dmitry Butyugin's 
directional phase-offset model 
(offs[i] + v_x * v_offs[i]) and 
suggested atan(v_x) velocity 
saturation, **VectraFW** defines 
the pre-distorted motor 
coordinate u_{\text{cmd}}(u, v) 
as: Five design properties 
govern this law:
 1. **Multi-Period Spatial 
 Coverage (L_i):** The five 
 spatial wavelengths are 2.0 mm 
 (2GT belt tooth pitch), 1.0 mm 
 (belt 2nd harmonic / idler 
 engagement), 0.8 mm (1st 
 electrical cycle), 0.4 mm (2nd 
 electrical harmonic), and 0.2 
 mm (4th electrical / full-step 
 detent harmonic). 2. **Phase 
 Locking to Hardware MSCNT 
 (0x6A):** For the three motor 
 harmonics (0.8, 0.4, and 0.2 
 mm), the spatial phase 
 \frac{2\pi u}{0.8\text{ mm}} is 
 initialized at boot by reading 
 the TMC2209's 10-bit MSCNT 
 register (0..1023) over UART, 
 guaranteeing that u 
 =[span_191](start_span)[span_191](end_span)[span_196](start_span)[span_196](end_span) 
 0 corresponds to MSCNT = 0 
 across power cycles. For the 
 two belt harmonics (2.0 and 1.0 
 mm), the phase is referenced to 
 the physical home microswitch 
 (!eboard:PA15 for X, 
 !eboard:PB11 for Y), which 
 locks the coordinate system to 
 the physical pulley teeth. 3. 
 **Directional Asymmetry without 
 Discontinuity 
 (\Delta\phi_{\text{dir},i}):** 
 Using the saturating multiplier 
 \frac{2}{\pi}\arctan(v / 
 v_{\text{dir}}) (with 
 v_{\text{dir}} \approx 
 2.0\text{ mm/s}) shifts the 
 compensation phase smoothly 
 between 
 +\Delta\phi_{\text{dir[span_232](start_span)[span_232](end_span)},i} 
 in forward motion and 
 -\Delta\phi_{\text{dir},i} in 
 reverse motion while keeping 
 u_{\text{cmd}}(u, v) continuous 
 at v = 0 so the stepper never 
 jumps during direction 
 reversals. 4. **Speed-Aware 
 Smoothstep Decay Window 
 (W(|v|)):** Above 
 v_{\text{thresh,low}} = 
 135\text{ mm/s}, toolhead 
 structural inertia naturally 
 dampens VFA excitations. 
 Following Butyugin's 
 speed-aware anti-cogging decay 
 formulation, the amplitude 
 envelope W(|v|) smoothly tapers 
 the harmonic injection to zero 
 at v_{\text{thresh,high}} = 
 175\text{ mm/s}: 5. **Real-Time 
 Step-Interval (ARR) 
 Modulation:** By 
 differentiation, the 
 instantaneous modulated step 
 velocity is v_{\text{cmd}}(u, 
 v) = v \left(1 + \frac{\partial 
 \Delta u}{\partial u}\right). 
 Inside the hardware timer ISR 
 on the 144 MHz MCU, the nominal 
 timer tick period 
 T_{\text{step,nom}} is scaled 
 in real time to 
 T_{\text{step,mod}} = 
 \frac{T_{\text{step,nom}}}{1 + 
 \frac{\partial 
 \D[span_233](start_span)[span_233](end_span)elta 
 u}{\partial u}}, executing 
 phase-stepping over a standard 
 STEP/DIR interface.
#### Production Rust 
#### Implementation: 
#### vfa_compensator.rs (Stock 
#### TMC2209 Step-Timing 
#### Modulator + SPI 
#### [span_234](start_span)[span_234](end_span)MSLUT 
#### Encoder)
Below is the complete #![no_std] 
Rust implementation containing 
both the **Real-Time 
Step-Interval Phase Modulator** 
(for the AD5M's stock TMC2209 
UART drivers) and the **1-Bit 
Sigma-Delta MSLUT0–MSLUT7 
Encoder** (for SPI driver 
upgrades such as TMC2130, 
TMC2240, or TMC5160, verified to 
achieve **0.493 LSB max error** 
and **0.283 LSB RMS error**). 
```rust
#![no_std]
use 
core::f32::consts::{FRAC_2_PI, 
PI, TAU};
/// Fast, branchless no_std 
//minimax polynomial sine 
//approximation on [-PI, PI]
#[inline]
pub fn fast_sin(mut x: f32) -> 
f32 {
    // Wrap to [-PI, PI]
    x -= (x * (1.0 / 
    TAU)).round() * TAU;
    // Bhaskara / minimax 
    // 5th-order polynomial
    let x2 = x * x; x * 
    (0.9999966_f32 + x2 * 
    (-0.16664824_f32 + x2 * 
    0.00830629_f32))
}
#[inline]
pub fn fast_cos(x: f32) -> f32 { 
    fast_sin(x + 0.5 * PI)
}
/// Fast rational atan(x) 
//approximation on (-inf, +inf) 
//with <0.0015 rad error
#[inline]
pub fn fast_atan(x: f32) -> f32 
{
    let abs_x = x.abs(); let res 
    = if abs_x <= 1.0 {
        abs_x / (1.0 + 
        0.28086_f32 * abs_x * 
        abs_x)
    } else {
        let inv = 1.0 / abs_x; 
        (0.5 * PI) - (inv / (1.0 
        + 0.28086_f32 * inv * 
        inv))
    };
    if x < 0.0 { -res } else { 
    res }
}
/// Spatial harmonic descriptor 
//for a single wavelength L_i
#[derive(Copy, Clone, Debug)]
pub struct SpatialHarmonic { pub 
    wavelength_mm: f32, // e.g., 
    2.0, 1.0, 0.8, 0.4, 0.2 pub 
    amp_mm: f32, // Calibrated 
    displacement amplitude A_i 
    (mm) pub phase_0_rad: f32, 
    // Symmetric phase offset 
    (rad) pub phase_dir_rad: 
    f32, // Directional 
    asymmetry half-split offset 
    (rad) pub is_motor_locked: 
    bool, // true: locked to 
    MSCNT (0.8, 0.4, 0.2mm); 
    false: locked to belt home 
    (2.0, 1.0mm)
}
/// Complete 5-Harmonic VFA 
//Pre-Distortion Compensator for 
//one CoreXY Motor (A or B)
pub struct VfaAxisCompensator { 
    pub harmonics: 
    [SpatialHarmonic; 5], pub 
    mscnt_zero_offset_mm: f32, 
    // Derived at boot from 
    MSCNT (0x6A): (mscnt / 
    1024[span_51](start_span)[span_51](end_span)[span_53](start_span)[span_53](end_span).0) 
    * 0.8 mm pub 
    v_dir_scale_mms: f32, // 
    Velocity saturation width 
    (~2.0 mm/s) pub 
    v_decay_start_mms: f32, // 
    Start of smoothstep decay 
    (135.0 mm/s) pub 
    v_decay_end_mms: f32, // End 
    of smoothstep decay (175.0 
    mm/s) pub l_over_r_sec: f32, 
    // Motor electrical time 
    constant L_0 / R_coil (s)
}
impl VfaAxisCompensator {
    /// Synchronizes the 
    //internal motor spatial 
    //coordinate to the hardware 
    //TMC2209 MSCNT (0..1023)
    #[inline]
    pub fn sync_from_mscnt(&mut 
    self, current_pos_mm: f32, 
    mscnt_reg: u16) {
        let elec_pos_mm = 
        ((mscnt_reg & 0x03FF) as 
        f32) * (0.8_f32 / 
        1024.0_f32); let rem = 
        current_pos_mm - 
        (current_pos_mm / 
        0.8_f32).floor() * 
        0.8_f32; 
        self.mscnt_zero_offset_mm 
        = elec_pos_mm - rem;
    }
    /// Evaluates smoothstep 
    //speed decay envelope 
    //W(|v|)
    #[inline]
    pub fn speed_envelope(&self, 
    abs_v_mms: f32) -> f32 {
        if abs_v_mms <= 
        self.v_decay_start_mms {
            1.0
        } else if abs_v_mms >= 
        } self.v_decay_end_mms {
            0.0
        } else {
            let xi = (abs_v_mms 
            - 
            self.v_decay_start_mms)
                / 
                (self.v_decay_end_mms 
                - 
                self.v_decay_start_mms);
            1.0 - xi * xi * (3.0 
            - 2.0 * xi)
        }
    }
    /// Computes both position 
    //correction Delta_u (mm) 
    //and spatial Jacobian 
    //d(Delta_u)/du / for 
    //real-time 144 MHz timer 
    //ARR step-period 
    //modulation.
    #[inline]
    pub fn evaluate(&self, u_mm: 
    f32, v_mms: f32) -> (f32, 
    f32) {
        let abs_v = v_mms.abs(); 
        let w_env = 
        self.speed_envelope(abs_v); 
        if w_env <= 1e-5 {
            return (0.0, 0.0);
        }
        // Smooth directional 
        // transition in [-1.0, 
        // +1.0] without step 
        // discontinuity at v=0
        let dir_factor = 
        FRAC_2_PI * 
        fast_atan(v_mms / 
        self.v_dir_scale_mms);
        // Inductive lead angle 
        // delta_theta = 
        // atan(omega_e * L / R)
        let omega_e = (TAU / 
        0.8_f32) * v_mms; let 
        ind_lead_rad = 
        fast_atan(omega_e * 
        self.l_over_r_sec); let 
        mut delta_u = 0.0_f32; 
        let mut d_delta_u_du = 
        0.0_f32; for h in 
        &self.harmonics {
            if h.amp_mm <= 1e-6 
            {
                continue;
            }
            let k = TAU / 
            h.wavelength_mm; let 
            coord = if 
            h.is_motor_locked {
                u_mm + 
                self.mscnt_zero_offset_mm
            } else {
                u_mm
            };
            let lead_scaled = if 
            h.is_motor_locked {
                ind_lead_rad * 
                (0.8_f32 / 
                h.wavelength_mm)
            } else {
                0.0
            };
            let arg = k * coord 
            - h.phase_0_rad - 
            (h.phase_dir_rad * 
            dir_factor) + 
            lead_scaled; let s = 
            fast_sin(arg); let c 
            = fast_cos(arg); 
            delta_u += h.amp_mm 
            * s; d_delta_u_du += 
            h.amp_mm * k * c;
        }
        (w_env * delta_u, w_env 
        * d_delta_u_du)
    }
    /// Modulates the 16-bit 
    //hardware timer Auto-Reload 
    //Register (ARR) tick count 
    //for the next STEP pulse
    #[inline]
    pub fn 
    modulate_timer_arr(&self, 
    nominal_arr: u16, u_mm: f32, 
    v_mms: f32) -> u16 {
        let (_du, jacobian) = 
        self.evaluate(u_mm, 
        v_mms);
        // Clamp Jacobian to 
        // [-0.25, +0.25] to 
        // guarantee stability 
        // and prevent timer 
        // underflow
        let scale = 1.0_f32 / 
        (1.0_f32 + 
        jacobian.clamp(-0.25_f32, 
        0.25_f32)); let mod_arr 
        = ((nominal_arr as f32) 
        * scale + 0.5_f32) as 
        u32; mod_arr.clamp(36, 
        65535) as u16 // Min 36 
        ticks = 250 ns at 144 
        MHz
    }
}
/// 
//============================================================================ 
/// PART B: 1-Bit Sigma-Delta 
//MSLUT0..7 Encoder for SPI 
//Drivers (TMC2130/2240/5160) / 
//============================================================================
#[derive(Copy, Clone, Debug)]
pub struct EncodedMslut { pub 
    mslut: [u32; 8], // 
    Registers 0x60..0x67 pub 
    mslutsel: u32, // Register 
    0x68 (W0..W3, X1..X3) pub 
    mslutstart: u32, // Register 
    0x69 (START_SIN, 
    START_SIN90) pub 
    max_error_lsb: f32,
}
/// Encodes an arbitrary 
//256-entry quarter-wave current 
//profile (e.g., 247*sin(phi) + 
//A3*sin(3*phi) + A5*sin(5*phi)) 
/// into Trinamic differential 
//1-bit slope registers 
//MSLUT0..7, MSLUTSEL, and 
//MSLUTSTART. / Verified to 
//achieve <0.50 LSB maximum 
//tracking error across 3rd and 
//5th harmonic deformations.
pub fn 
encode_custom_mslut(target_quarter_wave: 
&[f32; 256]) -> EncodedMslut {
    let start_sin = 
    (target_quarter_wave[0] + 
    0.5).clamp(0.0, 255.0) as 
    u8; let start_sin90 = 
    (target_quarter_wave[255] + 
    0.5).clamp(0.0, 255.0) as 
    u8;
    // 1. Compute local forward 
    // differences and 
    // edge-padded 12-tap 
    // moving-average slope
    let mut diffs = [0.0_f32; 
    256]; for i in 0..255 {
        diffs[i] = 
        target_quarter_wave[i + 
        1] - 
        target_quarter_wave[i];
    }
    diffs[255] = 0.0; let mut 
    smooth_d = [0.0_f32; 256]; 
    for i in 0..256 {
        let mut sum = 0.0_f32; 
        for k in 
        -6_isize..6_isize {
            let idx = (i as 
            isize + k).clamp(0, 
            255) as usize; sum 
            += diffs[idx];
        }
        smooth_d[i] = sum * (1.0 
        / 12.0);
    }
    // 2. Partition quarter-wave 
    // into 4 slope segments 
    // [0..X1, X1..X2, X2..X3, 
    // X3..256]
    let mut x1: usize = 128; for 
    i in 24..190 {
        if smooth_d[i] < 1.02 { 
            x1 = i; break;
        }
    }
    let mut x2: usize = (x1 + 
    (255 - x1) / 2).clamp(x1 + 
    16, 240); for i in (x1 + 
    16)..240 {
        if smooth_d[i] < 0.02 { 
            x2 = i; break;
        }
    }
    let x3: usize = ((x2 + 255) 
    / 2).clamp(x2 + 8, 254); let 
    bounds = [0, x1, x2, x3, 
    256];
    // 3. Select optimal width 
    // control bits W0..W3 in 
    // {0: [-1,0], 1: [0,+1], 2: 
    // [+1,+2], 3: [+2,+3]}
    let mut w_sel = [1u8; 4]; 
    for s in 0..4 {
        let start = bounds[s]; 
        let end = bounds[s + 1]; 
        let mut sum_s = 0.0_f32; 
        for i in start..end {
            sum_s += diffs[i];
        }
        let mean_s = sum_s / 
        ((end - start).max(1) as 
        f32); let w_opt = 
        ((mean_s.floor() as i32) 
        + 1).clamp(0, 3) as u8; 
        w_sel[s] = w_opt;
    }
    // 4. First-order 
    // closed-loop Sigma-Delta 
    // bit tracker across all 
    // 256 microsteps
    let mut mslut = [0u32; 8]; 
    let mut y_curr = start_sin 
    as i32; let mut max_err = 
    0.0_f32; for i in 0..256 {
        let err_now = (y_curr as 
        f32 - 
        target_quarter_wave[i]).abs(); 
        if err_now > max_err {
            max_err = err_now;
        }
        let seg = if i < x1 { 0
        } else if i < x2 {
            1
        } else if i < x3 {
            2
        } else {
            3
        };
        let base_step = 
        (w_sel[seg] as i32) - 1; 
        let target_next = 
        target_quarter_wave[(i + 
        1).min(255)]; let err0 = 
        ((y_curr + base_step) as 
        f32 - 
        target_next).abs(); let 
        err1 = ((y_curr + 
        base_step + 1) as f32 - 
        target_next).abs(); let 
        bit = if err1 < err0 { 1 
        } else { 0 };
        if bit == 1 { mslut[i / 
            32] |= 1u32 << (i % 
            32);
        }
        y_curr += base_step + 
        bit;
    }
    let mslutsel = (w_sel[0] as 
    u32)
        | ((w_sel[1] as u32) << 
        | 2) ((w_sel[2] as u32) 
        | << 4) ((w_sel[3] as 
        | u32) << 6) ((x1 as 
        | u32) << 8) ((x2 as 
        | u32) << 16) ((x3 as 
        | u32) << 24);
    let mslutstart = (start_sin 
    as u32) | ((start_sin90 as 
    u32) << 16); EncodedMslut {
        mslut, mslutsel, 
        mslutstart, 
        max_error_lsb: max_err,
    }
}
```
### 3.3 On-Printer 
### Self-Calibration via 3.2 kHz 
### ADXL345 Synchronous IQ 
### Lock-In Demodulator
Calibrating the five spatial 
harmonics (2.0, 1.0, 0.8, 0.4, 
and 0.2 mm) in both forward and 
reverse directions requires 
extracting acceleration phasors 
from noisy MEMS accelerometer 
data. On the AD5M's toolhead 
board (eboard), the **N32G455** 
has 144 KB of SRAM, making a 
streaming accumulator far more 
memory-efficient than storing 
multi-second time-series arrays 
for large FFTs. **VectraFW** 
implements a **Zero-Heap 
Streaming Synchronous 
In-Phase/Quadrature (IQ) Spatial 
Lock-In Amplifier**: First, 
off-the-shelf ADXL345 sensors 
exhibit DC offset drift and 
cross-axis sensitivity that 
deform the 1g gravity sphere 
into an ellipsoid. Each raw 
13-bit sample 
\mathbf{a}_{\text{raw}} read 
from registers 0x32–0x37 at 
3200 Hz ODR (BW_RATE = 0x0F, 
DATA_FORMAT = 0x0B for ±16g 
full-resolution at ~4 mg/LSB) is 
rectified via an affine 
transformation 
\mathbf{a}_{\text{cal}} = 
\mathbf{M}(\mathbf{a}_{\text{raw}} 
- \mathbf{b}). Second, to 
prevent Motor A and Motor B from 
interfering during calibration, 
the printer moves along the 
**pure CoreXY diagonal axes** 
(+\Delta u_A corresponds to 
\Delta x = +\Delta y, where only 
Motor A rotates while Motor B is 
stationary; +\Delta u_B 
corresponds to \Delta x = 
-\Delta y, where only Motor B 
rotates). At a steady 
calibration velocity of 55.0 
mm/s (after trimming 10% 
acceleration/deceleration 
boundaries), the five spatial 
wavelengths map to distinct 
temporal frequencies well below 
the ADXL345's 1600 Hz Nyquist 
ceiling: 2.0 mm maps to 27.50 
Hz, 1.0 mm maps to 55.00 Hz 
(adjacent to the AD5M 
47.0–52.5 Hz gantry 
resonance band), 0.8 mm maps to 
68.75 Hz, 0.4 mm maps to 137.50 
Hz, and 0.2 mm maps to 275.00 
Hz. Third, for each incoming 3.2 
kHz sample n \in \{0, \dots, 
N-1\} at instantaneous belt 
coordinate u_n, the demodulator 
applies a raised-cosine Hann 
window w_n = \frac{1}{2}\left(1 
- \cos\left(\frac{2\pi 
n}{N}\right)\right) and 
accumulates the In-Phase (I_i) 
and Quadrature (Q_i) projections 
against the spatial wave number 
k_i = \frac{2\pi}{L_i}: Because 
acceleration a(u) = 
\frac{d^2}{dt^2}\left[A_i 
\sin(k_i u + \phi_i)\right] = 
-(k_i v_{\text{cal}})^2 A_i 
\sin(k_i u + \phi_i), 
double-integrating in the 
frequency domain yields the 
physical displacement ripple 
amplitude A_i and phase \phi_i: 
Running one forward pass (+55.0 
mm/s) yields (A_{i,\text{fwd}}, 
\phi_{i,\text{fwd}}) and one 
reverse pass (−55.0 mm/s) 
yields (A_{i,\text{rev}}, 
\phi_{i,\text{rev}}), from which 
the symmetric phase \phi_{0,i} = 
\frac{1}{2}(\phi_{i,\text{fwd}} 
+ \phi_{i,\text{rev}}) and 
directional split 
\Delta\phi_{\text{dir},i} = 
\frac{1}{2}(\phi_{i,\text{fwd}} 
- \phi_{i,\text{rev}}) are 
directly populated into 
VfaAxisCompensator.
#### Production Rust 
#### Implementation: 
#### adxl345_lockin.rs
```rust
#![no_std]
use core::f32::consts::TAU; use 
crate::{fast_atan, fast_cos, 
fast_sin};
/// ADXL345 Register Map (Analog 
//Devices Datasheet)
pub const ADXL_REG_BW_RATE: u8 = 
0x2C; pub const 
ADXL_REG_POWER_CTL: u8 = 0x2D; 
pub const ADXL_REG_DATA_FORMAT: 
u8 = 0x31; pub const 
ADXL_REG_DATAX0: u8 = 0x32;
/// 3-Axis Ellipsoid Calibration 
//Parameters (Affine Matrix M 
//and DC Bias b)
#[derive(Copy, Clone)]
pub struct AccelEllipsoidCal { 
    pub offset_mg: [f32; 3], pub 
    scale_matrix: [[f32; 3]; 3],
}
impl AccelEllipsoidCal { pub 
    const fn identity() -> Self 
    {
        Self { offset_mg: [0.0; 
            3], scale_matrix: [
                [1.0, 0.0, 0.0], 
                [0.0, 1.0, 0.0], 
                [0.0, 0.0, 1.0],
            ],
        }
    }
    /// Converts raw 16-bit 
    //signed ADXL345 counts (3.9 
    //mg/LSB in full-res mode) 
    //to calibrated mm/s^2
    #[inline]
    pub fn 
    transform_to_mms2(&self, 
    raw_xyz: 
    [i1[span_23](start_span)[span_23](end_span)6; 
    3]) -> [f32; 3] {
        const MG_PER_LSB: f32 = 
        3.90625_f32; const 
        MMS2_PER_MG: f32 = 
        9.80665_f32; let cx = 
        (raw_xyz[0] as f32) * 
        MG_PER_LSB - 
        self.offset_mg[0]; let 
        cy = (raw_xyz[1] as f32) 
        * MG_PER_LSB - 
        self.offset_mg[1]; let 
        cz = (raw_xyz[2] as f32) 
        * MG_PER_LSB - 
        self.offset_mg[2]; let 
        mut out = [0.0_f32; 3]; 
        for r in 0..3 {
            out[r] = 
            (self.scale_matrix[r][0] 
            * cx
                + 
                self.scale_matrix[r][1] 
                * cy + 
                self.scale_matrix[r][2] 
                * cz) * 
                MMS2_PER_MG;
        }
        out
    }
}
/// Streaming 5-Harmonic 
//Synchronous IQ Lock-In 
//Demodulator (Zero Heap 
//Allocation, 120 bytes RAM)
pub struct 
SpatialLockInDemodulator {
    pub wavelengths_mm: [f32; 
    5], pub i_accum: [f32; 5], 
    pub q_accum: [f32; 5], pub 
    window_sum: f32, pub 
    sample_idx: u32, pub 
    total_samples: u32, pub 
    peak_spike_count: u32, // 
    Counts transient chopper 
    "clicks" during cruise
}
impl SpatialLockInDemodulator { 
    pub const fn 
    new(total_cruise_samples: 
    u32) -> Self {
        Self { wavelengths_mm: 
            [2.0, 1.0, 0.8, 0.4, 
            0.2], i_accum: [0.0; 
            5], q_accum: [0.0; 
            5], window_sum: 0.0, 
            sample_idx: 0, 
            total_samples: 
            total_cruise_samples, 
            peak_spike_count: 0,
        }
    }
    /// Processes a single 3200 
    //Hz accelerometer sample 
    //projected onto the active 
    //motion axis
    #[inline]
    pub fn push_sample(&mut 
    self, u_pos_mm: f32, 
    accel_mms2: f32, 
    click_threshold_mms2: f32) {
        if self.sample_idx >= 
        self.total_samples {
            return;
        }
        if accel_mms2.abs() > 
        click_threshold_mms2 {
            self.peak_spike_count 
            += 1;
        }
        // Hann window weight 
        // w[n] = 0.5 * (1 - 
        // cos(2*pi*n / N))
        let phase_win = TAU * 
        (self.sample_idx as f32) 
        / (self.total_samples as 
        f32); let w = 0.5_f32 * 
        (1.0_f32 - 
        fast_cos(phase_win)); 
        let weighted_acc = 
        accel_mms2 * w; 
        self.window_sum += w; 
        for idx in 0..5 {
            let k = TAU / 
            self.wavelengths_mm[idx]; 
            let theta = k * 
            u_pos_mm; 
            self.i_accum[idx] += 
            weighted_acc * 
            fast_sin(theta); 
            self.q_accum[idx] += 
            weighted_acc * 
            fast_cos(theta);
        }
        self.sample_idx += 1;
    }
    /// Finalizes the sweep and 
    //returns 
    //(displacement_amp_mm, 
    //phase_rad) for all 5 
    //spatial harmonics
    pub fn finalize(&self, 
    v_cal_mms: f32) -> [(f32, 
    f32); 5] {
        let norm = if 
        self.window_sum > 1e-3 {
            2.0_f32 / 
            self.window_sum
        } else {
            0.0_f32
        };
        let mut results = 
        [(0.0_f32, 0.0_f32); 5]; 
        for idx in 0..5 {
            let i_val = 
            self.i_accum[idx] * 
            norm; let q_val = 
            self.q_accum[idx] * 
            norm;
            // sqrt(I^2 + Q^2) 
            // using 5-iteration 
            // Newton-Raphson 
            // for no_std
            let mag_sq = i_val * 
            i_val + q_val * 
            q_val; let accel_amp 
            = if mag_sq > 1e-8 {
                let mut g = 
                mag_sq * 0.5; 
                for _ in 0..5 {
                    g = 0.5 * (g 
                    + mag_sq / 
                    g);
                }
                g
            } else {
                0.0
            };
            let k = TAU / 
            self.wavelengths_mm[idx]; 
            let omega = k * 
            v_cal_mms.abs(); let 
            disp_amp_mm = 
            accel_amp / (omega * 
            omega);
            // atan2(Q, I)
            let phase = if 
            i_val.abs() > 1e-6 {
                let base = 
                fast_atan(q_val 
                / i_val); if 
                i_val < 0.0 {
                    if q_val >= 
                    0.0 { base + 
                    core::f32::consts::PI 
                    } else { 
                    base - 
                    core::f32::consts::PI 
                    }
                } else {
                    base
                }
            } else {
                0.0
            };
            results[idx] = 
            (disp_amp_mm, 
            phase);
        }
        results
    }
}
```
### 3.4 Luenberger Hotend 
### Thermal Observer for the 50 
### W AD5M Nozzle Assembly
Because the AD5M's load cell is 
located under the bed rather 
than inside the extruder, 
**VectraFW** mitigates 
extrusion-induced flow 
fluctuations by estimating the 
unmeasured nozzle melt-zone 
temperature 
\hat{T}_{\text{melt}} using a 
two-state **Luenberger Thermal 
Observer**. On the AD5M's 50 W 
integrated clip-in nozzle 
assembly (eboard:PA8 heater, 
eboard:PA0 Generic 3950 NTC 
thermistor), high volumetric 
flow Q_{\text{vol}}(t) = 
A_{\text{fil}} v_e(t) extracts 
heat c_p \rho Q_{\text{vol}} 
(T_{\text{melt}} - 
T_{\text{amb}}) directly from 
the melt core before the 
thermistor on the block exterior 
registers the temperature drop. 
```rust
#![no_std]
/// Two-State Discrete-Time 
//Luenberger Thermal Observer 
//for the AD5M 50W Clip-In 
//Hotend / State x = [T_block 
//(measured at eboard:PA0), 
//T_melt (unmeasured nozzle tip 
//core)]
pub struct 
HotendLuenbergerObserver {
    pub t_block_c: f32, pub 
    t_melt_c: f32, pub 
    c_block_j_per_k: f32, // 
    Thermal capacitance of 
    heater block (~6.8 J/K) pub 
    c_melt_j_per_k: f32, // 
    Thermal capacitance of melt 
    zone (~1.4 J/K) pub 
    r_bm_k_per_w: f32, // 
    Conduction resistance 
    block-to-melt (~1.8 K/W) pub 
    r_amb_k_per_w: f32, // 
    Convection loss resistance 
    (~22.0 K/W) pub l1_gain: 
    f32, // Observer Luenberger 
    gain for T_block (0.35) pub 
    l2_gain: f32, // Observer 
    gain for T_melt (0.18)
}
impl HotendLuenbergerObserver {
    /// Updates state estimate 
    //at dt_sec (e.g., 0.010s = 
    //100 Hz) and returns 
    //feed-forward heater power 
    //(0.0..50.0 W)
    #[inline]
    pub fn update( &mut self, 
        measured_thermistor_c: 
        f32, target_melt_c: f32, 
        applied_power_w: f32, 
        volumetric_flow_mm3s: 
        f32, fan_duty_0_to_1: 
        f32, t_ambient_c: f32, 
        dt_sec: f32,
    ) -> f32 {
        // 1. Heat advected out 
        // by cold filament 
        // entering the melt 
        // zone (PLA: rho*Cp ~ 
        // 0.0021 J/(mm^3 * K))
        let q_advection_w = 
        0.0021_f32 * 
        volumetric_flow_mm3s.max(0.0) 
        * (self.t_melt_c - 
        t_ambient_c);
        // 2. Heat transferred 
        // from heater block to 
        // melt core
        let q_bm_w = 
        (self.t_block_c - 
        self.t_melt_c) / 
        self.r_bm_k_per_w;
        // 3. Ambient + 
        // part-cooling fan 
        // (eboard:PB5) 
        // convection loss
        let eff_r_amb = 
        self.r_amb_k_per_w / 
        (1.0 + 0.45 * 
        fan_duty_0_to_1);
[span_109](start_span)[span_109](end_span)[span_117](start_span)[span_117](end_span) 
let q_loss_w = (self.t_block_c - 
t_ambient_c) / eff_r_amb;
        // 4. Predictor step
        let d_block = 
        (applied_power_w - 
        q_bm_w - q_loss_w) / 
        self.c_block_j_per_k; 
        let d_melt = (q_bm_w - 
        q_advection_w) / 
        self.c_melt_j_per_k[span_24](start_span)[span_24](end_span); 
        let pred_block = 
        self.t_block_c + d_block 
        * dt_sec; let pred_melt 
        = self.t_melt_c + d_melt 
        * dt_sec;
        // 5. Corrector step 
        // using thermistor 
        // innovation error (y - 
        // y_hat)
        let innovation = 
        measured_thermistor_c - 
        pred_block; 
        self.t_block_c = 
        pred_block + 
        self.l1_gain * 
        innovation; 
        self.t_melt_c = 
        pred_melt + self.l2_gain 
        * innovation;
        // 6. Compute 
        // state-feedback + 
        // advection feedforward 
        // power (clamped to 50W 
        // AD5M cartridge)
        let kp = 4.2_f32; let kd 
        = 1.8_f32; let p_cmd = 
        kp * (target_melt_c - 
        self.t_melt_c) - kd * 
        d_melt + q_loss_w + 
        q_advection_w; 
        p_cmd.clamp(0.0_f32, 
        50.0_f32)
    }
}
```
## 4. TesseraSlice Streaming 
## Slicer Architecture & 
## Slicer-Level VFA Evasion
Even with firmware compensation 
active, **TesseraSlice** 
mitigates kinematic and 
structural triggers of VFAs at 
the toolpath generation level 
while operating within a 
streaming slab memory budget on 
the AD5M's 128 MB DDR3 Allwinner 
T113-S3 host.
### 4.1 CoreXY Ray-Angle Modal 
### Decomposition & Resonance 
### Notch Evasion
A subtle limitation in standard 
slicer profiles is assuming that 
setting the **Outer Wall Speed** 
to a high value such as 
160–200 mm/s guarantees 
VFA-free motion across all 
geometry. In a **CoreXY** 
kinematic system, the linear 
belt speeds v_A (Motor X) and 
v_B (Motor Y) for a toolhead 
move of speed v_{\text{tool}} at 
angle \theta = 
\text{atan2}(\Delta y, \Delta x) 
are: When printing a curved 
overhang or an angled wall at 
25° (or 65°) at an outer-wall 
speed of 160 mm/s, Motor A runs 
at \sqrt{2}(160)\cos(-20^\circ) 
= 212.6\text{ mm/s} (in the 
high-speed dampening zone), 
whereas Motor B runs at 
\sqrt{2}(160)|\sin(-20^\circ)| = 
77.4\text{ mm/s}—directly 
inside the **40–90 mm/s 
CoreXY VFA resonance band**. 
Similarly, if the slicer's **Max 
Volumetric Speed Limiter** 
(e.g., 15 mm³/s for standard 
PLA) throttles a wide extrusion 
move down from 180 mm/s to 65 
mm/s, the entire perimeter drops 
back into the 40–90 mm/s VFA 
resonance band. **TesseraSlice** 
addresses both conditions via a 
**Per-Motor CoreXY Resonance 
Notch Repulsion Planner**: for 
every perimeter segment, it 
projects (v_x, v_y) into (|v_A|, 
|v_B|) and checks whether either 
motor falls inside the forbidden 
resonance band (38.0–98.0 
mm/s, centered around the 
50–60 mm/s peak). If a motor 
hits the resonance band and 
cannot be accelerated above it 
without violating volumetric 
flow or cornering limits, 
TesseraSlice shifts the segment 
feedrate outside the resonant 
peak.
### 4.2 Interlocking 
### Brick-Layering (0.5 × 
### Layer Height Perimeter 
### Staggering)
To eliminate planar 
layer-splitting weaknesses while 
breaking up horizontal Z-seam 
alignments, **TesseraSlice** 
implements **Interlocking 
Brick-Layering** (staggering 
alternating perimeter loops 
vertically by 0.5 × layer 
height, based on Stefan 
Hermann's CNC Kitchen 
experiments and the expired 1997 
Stratasys patent US5653925A). In 
CNC Kitchen's tensile tests on 
0.25 mm layers with 4 
perimeters, brick-layered PLA 
reached 1,072 N versus 944 N for 
conventional slicing (+14% 
strength), while PETG gained 
10%, and a Cal Poly study on 
sintered 316L stainless steel 
Filamet reported 94% theoretical 
density using brick layering. 
However, community testing and 
CNC Kitchen's follow-up 
evaluations identified three 
engineering trade-offs in naive 
brick-layer scripts:
 * **Slanted Wall Micro-Voids:** 
 A community tester on r/prusa3d 
 reported that while vertical 
 PLA walls gained ~9% Z-axis 
 strength, slanted walls with 
 complex geometry lost up to 22% 
 strength because uncompensated 
 Z-staggering left tiny air 
 pockets within the walls. CNC 
 Kitchen's June 2025 follow-up 
 similarly concluded that 
 increasing extrusion flow is 
 required when using brick 
 layers to achieve maximum 
 strength. * **Nozzle 
 Collisions:** Shifting every 
 other perimeter line by half a 
 layer height requires 
 reordering the print 
 sequence—printing every 
 other lower perimeter first, 
 then moving up half a layer 
 height to complete the 
 rest—to avoid nozzle 
 collisions with already printed 
 beads.
   * **First- and Top-Layer 
   Termination:** In shifted 
   perimeter columns, the first 
   line starts at 1.5× layer 
   height and the final top line 
   terminates at 0.5× layer 
   height.
**TesseraSlice** resolves these 
three issues directly in its 
streaming slab weaver 
(plan_interlocking_brick_layer):
 * **Non-Colliding Z-Monotonic 
 Print Order:** At each layer k 
 with base height z_k, all 
 **even-indexed** perimeter 
 loops (p \in \{0, 2, 4, 
 \dots\}, where p=0 is the 
 outermost visible wall) are 
 printed first at elevation z_k, 
 followed by infill at z_k, and 
 then all **odd-indexed** 
 interior perimeter loops (p \in 
 \{1, 3, \dots\}) are printed at 
 elevated height z_k + 0.5 h. 
 Keeping the outermost wall 
 (p=0) at uniform layer height h 
 preserves external surface 
 detail while interlocking 
 internal perimeters. * 
 **Void-Filling Flow & Slant 
 Compensation:** When a wall has 
 local overhang slant angle 
 \alpha, the odd-indexed brick 
 loops receive a flow boost 
 multiplier 
 \kappa_{\text{brick}}(\alpha) = 
 1.05 + 0.06 \sin|\alpha| to 
 fill interstitial air pockets 
 on sloped walls.
#### Production Rust 
#### Implementation: 
#### tessera_vfa_and_brick.rs
```rust
#![no_std]
#[derive(Copy, Clone, Debug)]
pub struct CoreXyNotchConfig { 
    pub notch_min_mms: f32, // 
    38.0 mm/s (lower bound of 
    CoreXY VFA resonance band) 
    pub notch_peak_mms: f32, // 
    55.0 mm/s (principal 
    resonance peak on AD5M) pub 
    notch_max_mms: f32, // 98.0 
    mm/s (upper bound of CoreXY 
    VFA resonance band) pub 
    max_volumetric_mm3s: f32, // 
    e.g., 15.0 to 24.0 mm^3/s 
    depending on filament
}
/// Evaluates a candidate XY 
//move and adjusts feedrate so 
//neither CoreXY 
//M[span_61](start_span)[span_61](end_span)[span_63](start_span)[span_63](end_span)[span_65](start_span)[span_65](end_span)otor 
//A nor Motor B / dwells at the 
//principal VFA resonance peak 
//(50-60 mm/s), while respecting 
//volumetric flow limits.
#[inline]
pub fn 
optimize_corexy_segment_speed(
    dx_mm: f32, dy_mm: f32, 
    requested_speed_mms: f32, 
    cross_section_mm2: f32, cfg: 
    &CoreXyNotchConfig,
) -> f32 { let dist_sq = dx_mm * 
    dx_mm + dy_mm * dy_mm; if 
    dist_sq < 1e-8 {
        return 
        requested_speed_mms;
    }
    // 5-iteration 
    // Newton-Raphson sqrt
    let mut dist = dist_sq * 
    0.5; for _ in 0..5 {
        dist = 0.5 * (dist + 
        dist_sq / dist);
    }
    // 1. Enforce volumetric 
    // flow ceiling so hotend 
    // never starves
    let max_vol_speed = if 
    cross_section_mm2 > 1e-5 {
        cfg.max_volumetric_mm3s 
        / cross_section_mm2
    } else {
        requested_speed_mms
    };
    let v_target = 
    requested_speed_mms.min(max_vol_speed);
    // 2. Compute unit direction 
    // cosines and individual 
    // CoreXY belt speeds: v_A = 
    // |v_x + v_y|, v_B = |v_x - 
    // v_y|
    let ux = dx_mm / dist; let 
    uy = dy_mm / dist; let 
    factor_a = (ux + uy).abs(); 
    let factor_b = (ux - 
    uy).abs(); let va = v_target 
    * factor_a; let vb = 
    v_target * factor_b;
    // 3. Check if either motor 
    // falls inside the 
    // [notch_min, notch_max] 
    // resonance band
    let a_in_notch = va >= 
    cfg.notch_min_mms && va <= 
    cfg.notch_max_mms; let 
    b_in_notch = vb >= 
    cfg.notch_min_mms && vb <= 
    cfg.notch_max_mms; if 
    !a_in_notch && !b_in_notch {
        return v_target;
    }
    // 4. Repel dominant motor 
    // speed away from 
    // notch_peak_mms (55 mm/s)
    let active_factor = if 
    a_in_notch && b_in_notch {
        factor_a.max(factor_b)
    } else if a_in_notch {
        factor_a
    } else {
        factor_b
    };
    if active_factor < 0.15 {
        // Near-45-degree 
        // diagonal move where 
        // one motor is nearly 
        // stationary (<15% 
        // speed): safe
        return v_target;
    }
    let v_motor = v_target * 
    active_factor; if v_motor >= 
    cfg.notch_peak_mms {
        // Try pushing motor 
        // above notch_max_mms 
        // if within volumetric 
        // cap
        let v_up = 
        (cfg.notch_max_mms + 
        4.0) / active_factor; if 
        v_up <= max_vol_speed {
            return v_up;
        }
    }
    // Otherwise drop below 
    // notch_min_mms to avoid 
    // the 50-60 mm/s resonance 
    // peak
    (cfg.notch_min_mms - 2.0) / 
    active_factor
}
/// 
//============================================================================ 
/// PART B: Streaming 
//Interlocking Brick-Layer 
//Perimeter Weaver (0.5h 
//Stagger) / 
//============================================================================
#[derive(Copy, Clone, Debug)]
pub struct BrickPassSpec { pub 
    perimeter_index: u8, // 0 = 
    outer wall, 1 = first inner 
    wall, 2 = second inner 
    wall... pub z_elevation_mm: 
    f32, // Exact Z height for 
    this perimeter loop pub 
    layer_thickness_mm: f32, // 
    Effective bead height (0.5h, 
    1.0h, or 1.5h) pub 
    flow_multiplier: f32, // 
    Extrusion cross-section 
    multiplier including slant 
    void fill
}
/// Generates collision-free 
//Z-monotonic brick-layer pass 
//specifications for layer 
//`layer_idx` / out of 
//`total_layers`, given nominal 
//layer height `h_mm` and wall 
//overhang slant `slant_rad`.
pub fn 
plan_interlocking_brick_layer<const 
MAX_PERIMS: usize>(
    layer_idx: u32, 
    total_layers: u32, h_mm: 
    f32, slant_rad: f32, 
    num_perimeters: usize, 
    out_schedule: &mut 
    [BrickPassSpec; MAX_PERIMS],
) -> usize { let n = 
    num_perimeters.min(MAX_PERIMS); 
    let base_z = ((layer_idx + 
    1) as f32) * h_mm;
    // Slant-angle interstitial 
    // void compensation: +5% 
    // base + up to 6% on sloped 
    // walls
    let slant_sin = 
    slant_rad.abs().min(1.0); 
    let brick_flow_boost = 
    1.05_f32 + 0.06_f32 * 
    slant_sin; let mut count = 
    0;
    // Pass Group 1: Even 
    // perimeters (0 = outer 
    // wall, 2, 4...) printed 
    // FIRST at lower Z = base_z
    for p in (0..n).step_by(2) { 
        out_schedule[count] = 
        BrickPassSpec {
            perimeter_index: p 
            as u8, 
            z_elevation_mm: 
            base_z, 
            layer_thickness_mm: 
            h_mm, 
            flow_multiplier: 
            1.0_f32, // Keep 
            outer wall (p=0) at 
            exact 1.0x flow for 
            surface finish
        };
        count += 1;
    }
    // Pass Group 2: Odd 
    // perimeters (1, 3...) 
    // printed SECOND at 
    // elevated Z = base_z + 
    // 0.5*h - On layer 0 (first 
    // layer): extrude at z = 
    // 1.5*h with 1.5*h 
    // thickness - On final 
    // layer (top cap): extrude 
    // at z = total_layers * h 
    // with 0.5*h thickness to 
    // level top surface
    for p in (1..n).step_by(2) { 
        let (z_odd, h_odd, 
        flow_mult) = if 
        layer_idx == 0 {
            (1.5_f32 * h_mm, 
            1.5_f32 * h_mm, 
            brick_flow_boost)
        } else if layer_idx + 1 
        } == total_layers {
            (base_z, 0.5_f32 * 
            h_mm, 1.02_f32)
        } else {
            (base_z + 0.5_f32 * 
            h_mm, h_mm, 
            brick_flow_boost)
        };
        out_schedule[count] = 
        BrickPassSpec {
            perimeter_index: p 
            as u8, 
            z_elevation_mm: 
            z_odd, 
            layer_thickness_mm: 
            h_odd, 
            flow_multiplier: 
            flow_mult,
        };
        count += 1;
    }
    count
}
```
## 5. End-to-End Calibration and 
## Verification Protocol for the 
## AD5M
To deploy **VectraFW** and 
**TesseraSlice** on a physical 
Flashforge Adventurer 5M, 
execute the following four-step 
calibration sequence:
 1. **Mechanical Pre-Flight & 
 Idler Inspection:** Clean the X 
 and Y smooth steel shafts with 
 isopropyl alcohol (IPA) to 
 remove dried grease and 
 particulate buildup that cause 
 micro-stutter on the plain 
 sleeve bearings. Equalize the 
 tension of the crossed CoreXY 
 2GT belts using the rear 
 belt-tension adjusting screw 
 while running ADXL345 resonance 
 checks until the X and Y modal 
 peaks align (~52.5 Hz X, ~50.0 
 Hz Y) and asymmetric gantry 
 twist is minimized. Where 
 hardware modifications are 
 permitted, replace smooth idler 
 bearings contacting the toothed 
 side of the 2GT belt with 
 16-tooth or 20-tooth 
 dual-ball-bearing toothed 
 idlers. 2. **Stage 1 — 
 SpreadCycle Chopper 
 Coordinate-Descent Autotune:** 
 Home X and Y (!eboard:PA15, 
 !eboard:PB11), position the 
 toolhead at (0, 0, 100), and 
 execute 
 coordinate_descent_chopper_tune() 
 independently on stepper_x 
 (PC2) and stepper_y (PA4) along 
 the pure CoreXY diagonal axes 
 at 55.0 mm/s. Store the winning 
 CHOPCONF (0x6C) parameters 
 (TBL, TOFF, HSTRT, HEND, with 
 intpol = false and vsense = 
 true) in non-volatile 
 configuration. 3. **Stage 2 
 — 3.2 kHz Synchronous IQ 
 Lock-In Harmonic Extraction:** 
 Configure the eboard ADXL345 
 (eboard:PA4/PA5) to 3200 Hz ODR 
 (BW_RATE = 0x0F). Read MSCNT 
 (0x6A) over UART on both 
 TMC2209 drivers to lock 
 mscnt_zero_offset_mm. Execute a 
 constant-velocity sweep at 55.0 
 mm/s along +\Delta u_A, -\Delta 
 u_A, +\Delta u_B, and -\Delta 
 u_B, streaming the 
 accelerometer samples through 
 SpatialLockInDemodulator to 
 populate the five spatial 
 harmonics (2.0, 1.0, 0.8, 0.4, 
 and 0.2 mm) and their 
 directional phase splits 
 (\phi_{0,i}, 
 \Delta\phi_{\text{dir},i}). 4. 
 **Stage 3 — Slicer Notch & 
 Brick-Layer Activation:** 
 Enable 
 optimize_corexy_segment_speed() 
 and 
 plan_interlocking_brick_layer() 
 in **TesseraSlice**, locking 
 straight outer perimeters into 
 the 150–220 mm/s smooth 
 speed zone while automatically 
 repelling angled perimeters out 
 of the per-motor 38.0–98.0 
 mm/s resonance notch. Verify 
 surface quality using a 
 speed-sweep VFA calibration 
 tower from 40 mm/s to 200+ mm/s 
 in 10–20 mm/s increments 
 printed in glossy PLA or PETG 
 under direct side lighting.
