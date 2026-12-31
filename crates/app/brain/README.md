# The shape of the brain

`atlas.bin` holds 16,384 points on the surface of a human brain, sorted by
region. `occluder.bin` is a coarse shell inside it that hides the far side.

Both are derived from: Kristen Browne; Heidi Schlehlein. 2023. *3D Reference
Organ for Brain, Male v1.3.* <https://doi.org/10.48539/HBM929.XKCL.339>.
License: [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). The 283
surfaces of the model were sampled as points, scaled to one box and rounded.
The licensor does not endorse Cortex or this use.

They are the same bytes as in `apps/desktop/src/brain/*.generated.ts`, which
`apps/desktop/scripts/gen-brain-atlas.mjs` makes.
