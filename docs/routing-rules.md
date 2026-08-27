# Conservative routing fallback

Autoflow uses the effective net-class values returned by KiCad whenever they are available.
KiCad 10 does not expose every board constraint or custom rule through the current IPC read
model, so preview planning applies these additional conservative manufacturing floors:

- track width: `max(net-class width, 0.40 mm)`
- copper clearance: `max(net-class clearance, 0.25 mm)`
- copper-to-routed-edge clearance: `0.50 mm`, plus half the track width for centerline search
- routing grid: `0.25 mm`

The 0.40 mm width follows KiCad's introductory guidance for an uncongested two-layer board:
larger tracks are more robust, and the guide uses 0.40 mm. KiCad's current Board Setup
example shows general minima of 0.15 mm, while JLCPCB lists 0.10/0.10 mm as its 1 oz
two-layer production minimum. Autoflow stays above those limits. JLCPCB also recommends a
0.30 mm copper margin from milled edges. Autoflow raises that manufacturing recommendation to
0.50 mm because the current KiCad IPC read model does not expose the board-specific edge rule;
this also matches the validated development board's DRC constraint.

Sources:

- [KiCad 10 getting started: board setup and 0.40 mm tracks](https://docs.kicad.org/10.0/en/getting_started_in_kicad/getting_started_in_kicad.html)
- [KiCad 10 PCB Editor: net classes, constraints, and DRC](https://docs.kicad.org/10.0/en/pcbnew/pcbnew.html)
- [JLCPCB manufacturing capabilities](https://jlcpcb.com/capabilities/Capabilities)
- [JLCPCB guidance for copper near milled edges](https://jlcpcb.com/blog/how-to-avoid-damaged-traces-and-pads)

These values are not suitable evidence for high voltage, controlled impedance, RF, high
current, differential pairs, or length-constrained nets. Those remain outside the MVP. The
fallback policy is recorded in every preview, and live application remains gated on a KiCad
DRC comparison and connectivity validation.
