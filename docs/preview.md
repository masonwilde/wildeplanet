# wildeplanet-preview

Pages to look at a `.wp` planet file on. Crate `preview/`, reading through `wildeplanet-format`.

## `globe_page`

`globe_page <planet.wp> [--out <page.html>] [--cells <n>]`

| Flag | Meaning | Unless said |
|---|---|---|
| `--out` | where the page goes | the planet's path with `.html` |
| `--cells` | cells a face side the globe is drawn with, never more than the planet has | 512 |

`just view <planet.wp> [cells]` writes the page beside the planet and opens it with `xdg-open`.

Writes one HTML file with everything in it. It opens from disk with no server and no network,
in a browser with WebGL 2 and `DecompressionStream`.

The ground and each field are read a block at a time, and only the columns and values the
globe draws are kept (`PlanetGround::read_sampled`, `FieldReader::read_sampled`), so a planet
of any width is shown. Every block is still inflated once.

### The page

- The ground raised on a sphere, north (+y) up. Drag spins, the wheel zooms.
- **Relief raised**: ×1, true scale, to ×20.
- **Water**: on, the top of each column is drawn, the sea's level over a sea cell's ground
  under 0, and sea cells are blue. Off, the solid ground is drawn.
- **Rivers and lakes**: shown only where the planet has a `water` section. Every reach
  along its curve, `LINES_PER_SEGMENT` (4) straight lines between each two points, at its
  bed's height, drawn over the ground on the side facing the viewer, brighter the more it
  carries: the square root of its flow over the planet's greatest. Every body's outline, a
  line a side, at its water's height, in green. The ground under a body is drawn dry.
- **Landforms** (`DRAWN_LANDFORMS`), a checkbox for each kind the planet's `landforms` section
  has lines of. Every line along its curve, `LINES_PER_SEGMENT` (4) lines between each two
  points, over the ground on the side facing the viewer. Lines of other kinds are not drawn.

  | Kind | Box | Drawn at | Colour |
  |---|---|---|---|
  | `cliff` | Cliffs, `#cliffs=0` | its top | orange |
  | `ridge` | Ridges, `#ridges=0` | its top | yellow |
  | `valley floor` | Valley floors, `#valleys=0` | its foot | violet |
- **Point landforms** (`DRAWN_POINT_LANDFORMS`), a checkbox for each kind the planet's
  `point landforms` section has points of. Each point a square dot 7 screen pixels wide
  (`DOT_PX`) at its elevation, over the ground and the lines on the side facing the viewer.
  Points of other kinds are not drawn.

  | Kind | Box | Colour |
  |---|---|---|
  | `summit` | Summits, `#summits=0` | red |
  | `pass` | Passes, `#passes=0` | white |
- **Colour by**: `height`, then every layer the planet knows.
- The legend gives a measure's least and most on this planet and its unit, or the kinds' names.
  A signed measure's ends are the same distance either side of nought.
- A cell whose value is not known is grey.
- `page.html#layer=<name>&raise=<n>&water=0&watercourses=0&cliffs=0&ridges=0&valleys=0&summits=0&passes=0&yaw=<rad>&pitch=<rad>&gap=<radii>`
  opens the page so. `gap` is the viewer's height over the globe in radii.

### Layers

Each globe cell shows the planet's column, or a field's sample, at the cell's middle. Nothing
is a blend but the heights.

| Layer | From | Kind |
|---|---|---|
| `height` | solid elevation, or the column's top with water on, at cell corners: the mean of the cells meeting there | measure, m |
| `top rock` | material of the first `solid` stratum | kinds |
| `top of the ground` | form of the first stratum under any water | kinds |
| `soil depth` | that stratum's thickness where it is soil or loose ground, 0 where it is rock | measure, m |
| `soil stoniness`, `soil carbon`, `soil rust` | that stratum's traits where it is soil or loose ground and the file records the trait | measure, nought to 3 |
| `wearing rate` | `erosion_rate_m_per_my` | measure, m/My |
| `worn off` | `eroded_thickness_m` | measure, m |
| `bend, the sharper curvature` | `bend.curvature_along_per_m` | signed measure, 1/m |
| `strain of the deepest rock` | the last stratum's two log shortenings summed | signed measure, log |
| a field with category names | its first layer | kinds |
| any other field | the mean of its layers at the cell | measure, the field's unit |

`drains_to` is no layer: its numbers name reaches and bodies and measure nothing.

A layer known at no cell is left out. A measure is stored in 255 steps from its least to its
most. A layer of kinds names those met, up to 254.

### What the page holds

| Element | Holds |
|---|---|
| `script#list`, JSON | `name`, `radius_m`, `cells_per_side`, `faces` (each `normal`, `column_axis`, `row_axis` from `Face`), `watercourse_line_end_count`, `landforms` (each `kind`, `end_count` and `is_point`, in `DRAWN_LANDFORMS`' order then `DRAWN_POINT_LANDFORMS`'), `layers` (each `name` and either `unit`, `least`, `most`, `is_signed` or `kinds`) |
| `script#numbers`, base64 of zlib | solid corner heights then surface corner heights, `i16` little-endian, `6 × (cells + 1)²` each; a byte a cell, 1 for sea; a byte a cell for each layer in the list's order; then the water's line ends and after them each landform kind's in the list's order, two to a line or one to a point landform's dot, each five `f32` little-endian: direction, height in metres (a reach's bed, a body's water, a landform's top or foot, a point landform's elevation), flow in m³/s, −1 (`OUTLINE_FLOW`) for a line of a body's outline, −2 for a cliff, −3 for a ridge, −4 for a valley floor, −5 for a summit, −6 for a pass |

Cells are in grid order. Corners are face by face, row by row, `cells + 1` to a row.

### Measured

2026-12-15, test planet of radius 166,886 m, seed 1, 1,024 cells a face, drawn at 512: the page
is 8,228,226 bytes with 14 layers and the lines of 369 reaches, four to a segment. It was
7,659,458 with one line a segment. With lakes it is 8,261,827 bytes: the lines of 376 reaches
and the 12,634 sides of 276 outlines. With outlines along the contour, 11,892 sides, it is
8,254,909 bytes.

The same day, release build, 16 threads, peak memory and time to write the page:

| Planet | Drawn at | Peak memory | Time |
|---|---|---|---|
| 1,024 cells a face, 45,646,412 bytes | 512 | 856 MB | 2.4 s |
| 8,192 cells a face, 723,286,939 bytes | 512 | 926 MB | 5.8 s |
| 8,192 cells a face | 128 | 257 MB | 3.5 s |

Reading the ground whole, as the program did before, the first row took 2,278 MB and 3.5 s
and wrote the same page byte for byte.

### Loose

- The cube's rule is written twice, in `cube.rs` and in the page's vertex shader.
- Kinds are coloured by their place in the list, not by what they are.
- No readout of the value under the cursor.
- The page's drawing has no tests. It is checked by eye.
