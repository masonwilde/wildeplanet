# The `.wp` planet file

The file the `wildeplanet-format` crate (`format/`) writes and reads, and the crate's interface.

## Conventions

- Every number is little-endian.
- A text is a `u16` count of bytes, then that many bytes of UTF-8.
- A value not known is 0 where it is a number into a list, and NaN where it is a measure.
- A deflate stream is raw deflate, with no zlib or gzip wrapper.

## The grid

`cube::CubeGrid`: an equiangular cube sphere, six faces of `cells_per_side` × `cells_per_side`
cells.

- Grid order: face by face in `Face::ALL`'s order (`PlusX`, `MinusX`, `PlusY`, `MinusY`, `PlusZ`,
  `MinusZ`), row by row, along a row. `CubeGrid::sample_index(face, row, column)` gives it.
- A cell is named by its row, then its column, in every call of the crate. A face coordinate is
  `(u, v)`, `u` along a row and `v` down the rows.
- A cell's sample is at face coordinate `(column + 0.5, row + 0.5)` on a face running from 0 to
  `cells_per_side` each way.
- A grid is stored as its `cells_per_side`, a `u32`. A file that stores 0 is refused.
  `CubeGrid::new(0)` is taken as 1.

## The container

| Part | Bytes | Deflated |
|---|---|---|
| `MAGIC`, `wplanet\0` | 8 | no |
| `VERSION`, 4 | `u32` | no |
| name | text | no |
| seed | `u32` | no |
| radius, metres | `u32` | no |
| sections, one after another | | each piece of a section on its own |
| directory | | one stream |
| where the directory starts | `u64` | no |
| `wplanend` | 8 | no |

- The last 16 bytes say where the directory is. A reader opens the file from its end.
- No section is required and none comes first. No two sections share a name.

**The directory**, inflated: a `u32` count of sections, then for each:

| Part | Bytes |
|---|---|
| name | text |
| kind: 1 field, 2 ground, 3 orbit, 4 water, 5 landforms, 6 point landforms, any other number a `SectionKind::Other` | `u8` |
| where the section starts in the file | `u64` |
| its length in the file | `u64` |
| its length inflated | `u64` |
| length of its description | `u32` |
| its description, in its kind's layout | |

A reader lists a section of a kind it does not know as `SectionKind::Other(code)` and passes over
it.

**Refused on opening** (`io::ErrorKind::InvalidData`):

| Refused | Error text |
|---|---|
| first 8 bytes not `MAGIC` | `not a wildeplanet file` |
| a version other than 3 | `a version of the planet file this reader does not read` |
| no tail, or a tail pointing outside the file | `a planet cut short` |
| a directory inflating past 64 MiB | `a directory longer than a reader will read` |
| a section past the directory's start | `a section lies outside the file` |
| two sections of one name | `a second section of one name` |
| bytes after the last counted entry | `the directory holds more than the sections it counts` |

## The ground

One section named `ground` (`ground::SECTION_NAME`), kind 2. Every cell's surface and column, cut
into blocks a reader inflates one at a time.

**Blocks.** A block is a square of `block_side` × `block_side` cells on one face.

- `block_side` is a power of two that divides `cells_per_side`, at most `MAX_BLOCK_SIDE` (1,024).
- `BlockLayout::new` gives the largest power of two up to `DEFAULT_BLOCK_SIDE` (64) that divides
  `cells_per_side`.
- Block order: face by face, row by row, along a row (`BlockLayout::block_ids`).
- Cell order within a block: row by row, along a row (`BlockLayout::block_cells`).

**Pieces.** A block is stored as pieces, each its own deflate stream, in this order:

| Piece | Holds |
|---|---|
| surface | each cell's elevation, the ice on it and whether it is sea |
| band 0 | each cell's ice, the strata whose tops lie above the first band top, and each column's state |
| band *k*, *k* ≥ 1 | each cell's strata whose tops lie from band top *k*−1 down to band top *k* |

**Bands.**

- Depth is counted down from the solid ground, under any ice at the column's top. Ice at the
  top is always in band 0.
- A stratum lies whole in the band its top's depth falls in, however far down it reaches.
- A stratum whose top lies exactly on a band top is in the deeper band.
- A stratum of thickness not known reaches down without end: every stratum under it is in the
  last band.
- A thickness under 0 read from a file counts as 0.
- A column is band 0's strata, then band 1's, and so on.
- A band piece is no bytes, inflated length 0, where neither it nor any deeper band of the block
  holds a stratum. Band 0 is always stored. A band holding no strata over a band that holds some
  is stored.
- `GroundLayout::new` gives two bands cut at `DEFAULT_FIRST_BAND_DEPTH_M` (100.0 m).

**The description:**

| Part | Bytes |
|---|---|
| grid, `cells_per_side` | `u32` |
| `block_side`, cells | `u32` |
| recorded traits: bit 0 stony, bit 1 carbon, bit 2 rust | `u8` |
| count of band tops, then each band top in metres, deepening (`band_tops_m`) | `u8`, then `f32` each |
| material names: a count, then each name. The first is number 1 | `u8`, then texts |
| form names, the same | `u8`, then texts |
| for each block in order, for each of its pieces in order: length in the file, length inflated | `u32`, `u32` |

The pieces lie in the section in that order with nothing between them. A piece starts at the
section's start plus the file lengths of the pieces before it.

**The surface piece**, for a block of N cells:

| Array | Type |
|---|---|
| `elevation_m`: the column's top in metres over the sea, the ice's top where there is ice | N × `i16` |
| `ice_depth_m`: ice and snow on the solid ground, whole metres, 0 on bare ground | N × `u16` |
| `is_sea`: cell *i* is bit *i* mod 8 of byte *i* / 8, from the lowest bit | ⌈N/8⌉ bytes |

- A cell's elevation and each of its strata's thicknesses are means over the cell by area,
  not the values at its middle. The test planet writes the middle's.
- Solid elevation is `elevation_m` − `ice_depth_m` (`Surface::solid_elevation_m`, `i32`).
- The writer works out `ice_depth_m` from the column's top ice strata, rounded and held to
  0 ..= 65,535 (`Column::whole_ice_depth_m`). The strata hold the true depth.
- `PlanetGround::from_solid_elevations` stores a column's top as its solid elevation plus
  that whole `ice_depth_m`, so the solid elevation reads back exactly. Only a top past what
  an `i16` holds is held to it and does not. A writer that pushes cells itself gives the top.
- The sea is the cells marked sea (The sea, below).

**A band piece**, for a block of N cells holding S strata in the band:

| Array | Type | One for each | Not known |
|---|---|---|---|
| strata the cell has in this band | `u8` | cell | |
| whether the cell has strata in a deeper band: cell *i* is bit *i* mod 8 of byte *i* / 8, from the lowest bit | ⌈N/8⌉ bytes | cell | |
| material, a number into the file's material names | `u8` | stratum | 0 |
| form, a number into the file's form names | `u8` | stratum | 0 |
| traits | `u8` | stratum | each amount 0 |
| thickness, metres | `f32` | stratum | NaN |
| age, million years before the planet's present | `f32` | stratum | NaN |
| setting, `Setting::number` | `u8` | stratum | 0 |
| event, `Event::number` | `u8` | stratum | 0 |
| event's age, million years before the planet's present | `f32` | stratum | NaN |
| strain along its axis, `log_shortening_along` | `f32` | stratum | NaN |
| strain across its axis, `log_shortening_across` | `f32` | stratum | NaN |
| strain's axis | 3 × `f32` | stratum | 0, 0, 0 |
| bed, a number | `u32` | stratum | 0 |
| **band 0 only:** bend along its axis, `curvature_along_per_m`, 1/m | `f32` | cell | NaN |
| bend across its axis, `curvature_across_per_m`, 1/m | `f32` | cell | NaN |
| bend's axis | 3 × `f32` | cell | 0, 0, 0 |
| `eroded_thickness_m`, metres | `f32` | cell | NaN |
| `erosion_rate_m_per_my`, metres a million years | `f32` | cell | NaN |

- Strata lie in cell order, each cell's from the top down.
- A stratum is 41 bytes (`STRATUM_BYTES`). A column's state is 28 bytes (`COLUMN_STATE_BYTES`),
  in band 0 only.
- A strain is known exactly where its first amount is not NaN; a bend the same.
- A column has at most 255 strata (`MAX_STRATA`), its bands together.

**Strata.**

- The column's top is `elevation_m`. A boundary lies at the elevation less the thicknesses above
  it.
- Ice strata are the strata from the top whose form is `ice` or `snow` (`Form::is_ice`),
  before the first stratum of any other form. Their material is `ice`.
- No stratum is liquid water. Rivers and lakes are the `water` section's, the sea the sea
  cells'. Water under the ground, a flooded cave or an aquifer, is not said.
- An air stratum, one whose form is `gas` (`Form::is_gas`), is empty space of its thickness
  between the stratum over it and the one under: an overhang, an arch, an undercut, a cave.
  The columns beside it say what it opens onto. Its material is `air`.
  - Air over a column's top is never stored.
  - Not known and empty stay apart: a stratum of unknown material is rock or ice nobody
    named.
  - Its traits, age, setting, event and strain are stored as given and say nothing.
  - Depths are thicknesses summed, air's included. Solid elevation is the top of the highest
    ground, a roof's where there is one. Ice under a roof is an ice stratum lower down and is
    not among the column's ice strata.
  - A band of a column cut by depth may begin or end in air.
- A last stratum whose depth is not known has thickness not known.
- A loose or soil stratum's thickness is the cell's average.

**Traits**, one byte, four amounts of 2 bits, each 0 to `Traits::MAX` (3):

| Bits | Field |
|---|---|
| 0 to 1 | `stony` |
| 2 to 3 | `carbon` |
| 4 to 5 | `rust` |
| 6 to 7 | `spare` |

A trait the description does not record is 0 in every stratum, whatever was pushed and whatever
the file's bytes hold. `spare` is stored and read as it is.

**Strain** (`columns::Strain`). How far the stratum has been shortened or stretched in the plane of
its layering since it was laid: the natural log of its length when laid over its length now, along
its axis and across it. Over 0 shortened, under 0 stretched. The axis is the direction it was
shortened most.

**Bend** (`columns::Bend`). How the column's plate is bent under its loads: curvature along its
axis and across it, per metre. Over 0 arched up, under 0 sagged down. The axis is the direction
the bend is sharper in; the sharper bend's crest or trough runs across it.

Both axes are of length one, lying in the ground, in the planet's own frame.

**Bed** (`Stratum::bed`). The bed a stratum is what is left of under its cell.

- Two strata of one planet with the same number are one bed, whatever cells they lie under and
  however much of it each has left.
- 0 is what is no bed: ice, soil and loose ground. It reads as `None`.
- The numbers are the writer's own and say nothing else. A reader joins beds across cells by
  them and reads no order from them.

**Wear** (`columns::ColumnState`). `eroded_thickness_m` is the rock taken off the top since the
rock now at the top was last covered. `erosion_rate_m_per_my` is how fast the top is being taken
off at the planet's present.

**Names.** Materials and forms are stored by number into the file's own name lists.

- A reader matches names to the crate's lists. A name the crate does not know reads as `None`
  and keeps its name (`Column::material_name`, `Column::form_name`).
- `GroundLayout::new` lists every material and form the crate knows, in crate order
  (`NameTable::known`).
- A setting or event number past the crate's list reads as `None`.

**Refused on opening the ground** (`GroundReader::open`):

| Refused | Error text |
|---|---|
| no section `ground` of kind 2 | `a planet without ground` |
| `block_side` not a power of two up to 1,024 that divides the grid | `a block's side is not a power of two that divides its grid's` |
| band tops not finite, not over 0, not deepening, or over 255 bands | `the bands do not deepen from the ground` |
| a name list over 255, an empty name or a name twice | `more names in one planet than a byte numbers`, `a name that is empty or listed twice` |
| piece lengths not one pair for every piece | `a section's pieces are not those its blocks have` |
| a surface piece not inflating to N × 4 bytes, or a band piece over what N cells of 255 strata fill | `a piece longer than its block's cells can fill` |
| piece lengths not summing to the section's | `a section's pieces are not as long as its section` |

**Refused on reading a piece:**

| Refused | Error text |
|---|---|
| a piece inflating to other than its stated length | `a piece does not inflate to what its planet says` |
| a material or form numbered past the file's names | `a stratum is numbered past the names its planet lists` |
| bytes left after a band's arrays | `a band holds more than its strata` |
| a block or tile off its face (`InvalidInput`) | `a block off its face`, `a tile off its face` |
| a band past the last (`InvalidInput`) | `a band the planet does not have` |
| `Depth::DownToM(NaN)` (`InvalidInput`) | `a depth that is not a number` |

A piece is given room for at most `MAX_INFLATION_RATIO` (1,032) times its deflated length before
it is inflated.

## A field

One section of kind 1, named for the field. One value a sample of a grid of its own, in one layer
or several.

**Blocks.** The field's grid is cut into blocks by the ground's rule, so a field on the ground's
grid has the ground's blocks. Each block is one piece, its own deflate stream: the block's values
in the first layer, in the block's cell order, then the second layer, and so on, in the stored
type. The pieces lie in the section in block order with nothing between them.

**The description:**

| Part | Bytes |
|---|---|
| grid, `cells_per_side` | `u32` |
| `block_side`, cells | `u32` |
| `layer_count` | `u32` |
| `stored_type`: 1 `U8`, 2 `I16`, 3 `U16`, 4 `F32`, 5 `U32` | `u8` |
| `scale` | `f64` |
| `offset` | `f64` |
| whether a stored number means no data: 0 no, else yes | `u8` |
| `no_data`, 0 where there is none | `f64` |
| `unit` | text |
| `layer_names`: 0 `Plain`, 1 `Year`, 2 `Named` | `u8` |
| for `Year`, `first_start_year_fraction`: the share of a year after the northern winter solstice the first layer begins | `f64` |
| for `Named`, a count and each layer's name | `u16`, then texts |
| `category_names`: a count and the name of each stored number from 1 up; 0 for a measure | `u16`, then texts |
| for each block in order: its piece's length in the file, length inflated | `u32`, `u32` |

A sample's value is stored × `scale` + `offset`, or no data where the stored number equals
`no_data`.

**Refused on opening a field:**

| Refused | Error text |
|---|---|
| an unknown stored type | `a field stored as no type a reader knows` |
| an unknown `layer_names` code | `a field whose layers no reader knows` |
| `Named` names not as many as `layer_count` | `a field names more or fewer layers than it holds` |
| `block_side` not a power of two up to 1,024 that divides the grid | `a block's side is not a power of two that divides its grid's` |
| a block of every layer over `u32::MAX` bytes | `a field of more layers than a block's piece holds` |
| a `Year` whose `first_start_year_fraction` is not finite | `a field's year begins at no fraction of a year` |
| piece lengths not one pair for every block | `a section's pieces are not those its blocks have` |
| a piece not inflating to cells × layers × the stored type's bytes | `a piece longer than its block's cells can fill` |
| piece lengths not summing to the section's | `a section's pieces are not as long as its section` |

**Refused on reading a field whole:** one too large for memory to count (`a field too large to
hold whole`), and one whose pieces say they inflate to more than 1,032 times the section's bytes
(`a field holds more than its bytes could inflate to`), before room is made for it.

## The orbit

One section named `orbit` (`orbit::SECTION_NAME`), kind 3, with no bytes of its own. A file may
have none. Its description:

| Part | Bytes |
|---|---|
| `axial_tilt_rad`, how far the axis leans from upright on the orbit | `f64` |
| `day_s`, noon to noon | `f64` |
| `year_s`, once round the star | `f64` |

- The planet turns about `+Y`, which is north, eastward as Earth does. The four side faces
  count their rows down from it.
- The orbit is a circle. The star's strength and where in its year the planet is are not said.
  A field of `Year` layers says where in the year its own layers lie.

**Refused, by the writer and on reading:**

| Refused | Error text |
|---|---|
| a tilt outside 0 to π, or not a number | `an orbit's tilt is not from nought to a half turn` |
| a day or a year not finite and over 0 | `an orbit's day or year is no length of time` |
| a description longer than the three numbers | `an orbit holds more than its three numbers` |
| a section named `orbit` of another kind | `a section named orbit that is no orbit` |

## Curves

A line finer than the ground's cells is a curve through points, each a direction from the
planet's middle. `curve::place_between(before, from, to, after, share)` is the place a share
of the way from `from` to `to`, on the curve through four points one after another. It is the
centripetal Catmull-Rom curve on the points as vectors, made unit length:

```
knot_before = 0
knot_from   = knot_before + |from − before|^0.5
knot_to     = knot_from   + |to − from|^0.5
knot_after  = knot_to     + |after − to|^0.5
at          = knot_from + share × (knot_to − knot_from)

between(low, high, one, other) = ((high − at) × one + (at − low) × other) ÷ (high − low)

first  = between(knot_before, knot_from, before, from)
second = between(knot_from,   knot_to,   from,   to)
third  = between(knot_to,     knot_after, to,    after)
early  = between(knot_before, knot_to,   first,  second)
late   = between(knot_from,   knot_after, second, third)
place  = between(knot_from,   knot_to,   early,  late), made unit length
```

- Worked in `f64`. The place at share 0 is `from` and at share 1 is `to`.
- `from` and `to` are two places. A `before` at `from`, or an `after` at `to`, is taken as
  the mirrored point below.
- Where there is no point before an end, it is the end's neighbour mirrored through the
  end: `2 × end − neighbour` (`curve::mirrored_through`).
- Points on one great circle give a curve on it. The curve does not turn back between two
  near points with far neighbours, which the curve of evenly spaced knots does (tested).

`curve::Curve` is a run of such points, open or closed back onto its first, with segment
`n` from point `n` to the next. A closed curve takes the points before and after round the
ring, an open one the mirrored points.

| Refused by `Curve::new` | Error text |
|---|---|
| fewer than 2 points, or than 3 closed | `a curve through too few points` |
| a direction of no length | `a curve's point with no direction` |
| two points one after the other at one place, a closed curve's last and first among them | `a curve through one place twice running` |

No section holds a `Curve` itself yet. The watercourses' reaches run on the same curve.

## The water

One section named `water` (`water::SECTION_NAME`), kind 4. A file may have none. It holds the
planet's water off the sea.

- Where water runs, river or creek, as reaches: lines of points from upstream down, each
  flowing into at most one other reach or one body.
- Where water stands, lake or pond, as bodies: an outline and the height of the water.

The section is pieces deflated apart, one after another: `P` pieces of reaches, `Q` pieces of
bodies, then one piece that is the index. It is read whole, or by place: the index says which
reaches and bodies are near a tile, and only the pieces holding those are inflated.

Its description:

| Part | Bytes |
|---|---|
| reaches | `u32` |
| reach points in all | `u32` |
| bodies | `u32` |
| the index's tiles a face side, 1 to 1,024 (`MAX_INDEX_CELLS_PER_SIDE`) | `u32` |
| pieces of reaches, `P`, 0 only where there are no reaches | `u32` |
| pieces of bodies, `Q`, 0 only where there are no bodies | `u32` |
| the number of the first reach of each piece of reaches, the first 0, rising | `P` × `u32` |
| the number of the first body of each piece of bodies, the first 0, rising | `Q` × `u32` |
| for each piece, the index last: deflated length, inflated length | (`P` + `Q` + 1) × 2 × `u32` |

Reaches and bodies together are no more than `u32::MAX` − 16. A reach's number and a body's
number are their places in the writer's lists, and the pieces hold them in that order.

A piece of reaches, inflated:

| Part | Bytes |
|---|---|
| for each reach: its points | `u32` |
| what it flows into: a reach's number, or the reach count plus a body's number, or `u32::MAX` for nothing | `u32` |
| the reach flowing into it whose curve it follows (below), by number, `u32::MAX` for none | `u32` |
| then for each point: direction from the planet's middle, unit length | 3 × `f32` |
| bed elevation, metres from sea level | `f32` |
| flow, m³/s, the year's mean | `f32` |

A piece of bodies, inflated:

| Part | Bytes |
|---|---|
| for each body: its outline's corners | `u32` |
| the reach that leaves it, by number, `u32::MAX` for none | `u32` |
| the water's elevation, metres from sea level | `f32` |
| then for each corner: direction from the planet's middle | 3 × `f32` |

The index piece, inflated. Its tiles are the cells of a `CubeGrid` of the side the description
says, in grid order. The grid is the section's own and the writer's choice
(`DEFAULT_INDEX_CELLS_PER_SIDE`, 128, unless it has reason for another):

| Part | Bytes |
|---|---|
| for each tile, where its reaches begin in the list below, then where the last tile's end | (tiles + 1) × `u32` |
| reach numbers, each tile's rising | `u32` each |
| for each tile, where its bodies begin in the list below, then where the last tile's end | (tiles + 1) × `u32` |
| body numbers, each tile's rising | `u32` each |

- A tile lists every reach whose curve crosses it, and reaches that pass within a tile of it.
  The writer finds a reach's tiles by looking along its curve at places no more than half the
  narrowest tile's width apart, and lists the reach in each tile found and the eight round it.
- A tile lists every body any of whose inside lies in it: the tiles found along its outline
  as a reach's are, and every tile inside those.
- A writer begins a new piece once the last holds 64 KiB (`PIECE_BYTES`). A reader after one
  reach inflates its piece, so a writer that lists its reaches place by place makes a tile's
  reaches cheap to read.
- A reach stores the reach it follows so that its curve can be worked out from three reaches:
  itself, the one it flows into and the one it follows.

### Bodies of standing water

**The water fills the ground.** Inside a body's outline, ground under the water's elevation
is under water, at whatever detail a reader has its ground, and ground over it is dry.

- The outline is not the shore. The shore is where the water's elevation meets the ground,
  so it sharpens with the ground's detail. Ground over the water inside the outline is an
  island.
- Only the outline decides where. A hollow inside it and under the water is wet whether or
  not the ground joins it to the rest. A writer that wants a hollow dry draws the outline
  round it.
- The water lies on the ground's top. Air inside a column under a body is air.
- The ground's columns say the floor. The file does not check that the ground has the
  hollow. No stratum holds the water.
- No depth is stored.

**The outline** is corners joined by great-circle arcs, the last to the first.

- It fits in half the sphere, and its inside is the side that does. A place is inside where
  the outline goes round it (`WaterBody::contains`).
- It does not cross itself, and two bodies' outlines do not cross. They may touch.
- One outline may lie wholly inside another: a pond on an island in a lake. A place inside
  several has the water of the innermost (`Water::body_at`, `innermost_body_containing`),
  whatever order they are listed in.

**Reaches meet a body** in its water: a reach that flows into a body ends inside the outline
with its bed no higher than the water, and the reach that leaves begins inside likewise.

- Reaches do not run through a body. A body's floor may lie under its sill.
- The first point of the reach that leaves is the sill, and its bed the sill's height. How
  far under the water it lies is not checked.
- One reach at most leaves a body. No reach flows into that reach, and it leaves no other
  body.
- A reach that flows into a body brings its own flow to its last point, and its curve ends
  there as at a mouth. What leaves need not be what enters.
- A body nothing leaves ends its basin, as a reach flowing into nothing does.

**The sea** is not a body. It is the ground's cells marked sea in the surface piece
(`Surface::is_sea`, `PlanetGround::is_sea`).

- It stands at 0 (`SEA_LEVEL_M`): elevations are counted from it, so no level is stored.
- Inside a sea cell, ground under 0 is sea at whatever detail a reader has its ground, so a
  coast is where the ground meets 0 and sharpens with the ground. Ground over 0 in a sea
  cell is an island.
- A cell not marked is dry however low. Which ground the sea reaches is the writer's answer;
  a basin under 0 behind a ridge is dry if its writer leaves it unmarked.
- Where a sea cell meets a land cell, the shore between them is the reader's.

### Reaches

- A reach that flows into nothing ends at a mouth, or wherever its water goes no further.
- A reach ends at the very point the reach it flows into begins with, bit for bit. Several
  reaches may flow into one: a confluence is where a reach begins.
- A bed is the watercourse's own, and may lie under the ground's `solid_elevation_m` where
  it runs in a valley narrower than a cell.
- Points are as far apart as their writer chose. Nothing ties them to the ground's grid.
- No width and no depth of water is stored. A reader works them out from the flow.

**Between its points** a reach runs on the curve through them (Curves, above;
`Water::curves()`, `ReachCurve::place_at(segment, share)`). Segment `n` of a reach
runs from its point `n` to the next.

| For a segment | Is |
|---|---|
| the point before a reach's first | the last but one point of the reach flowing into it whose last but one point has the greatest flow, the first such in the list; the mirrored point where no reach flows into it |
| the point after a reach's last | the second point of the reach it flows into; the mirrored point where it flows into nothing or into a body |
| the bed's elevation at a share | straight between the segment's two points by the share |
| the flow at a share | straight likewise; on the last segment of a reach that flows into another, the segment's first point's all the way |

- So the channel bringing the most water runs through a junction without a corner, and a
  lesser one turns into it.
- The bed is not on the curve, so it never rises between two points in order.
- A reach's last point holds the flow of the reach it joins, which is not the reach's own
  until that point.

**Refused, by the writer and on reading:**

| Refused | Error text |
|---|---|
| a reach of fewer than two points | `a reach of fewer than two points` |
| a direction, bed or flow that is not a number, a direction of no length, or a flow under 0 | `a reach point that could not be` |
| two points of a reach one after the other with one direction | `a reach through one place twice running` |
| a bed higher than the point upstream of it in its reach | `a watercourse's bed rises downstream` |
| a reach flowing into a place past the list's end | `a reach flows into one there is not` |
| a reach whose last point is not the first of the one it flows into | `a reach does not end where the one it flows into begins` |
| water flowing round in a ring, by reaches or through bodies | `water that flows round in a ring` |
| a reach flowing into a body past the list's end | `a reach flows into a body there is not` |
| a reach meeting a body, at its last point flowing in or its first leaving, outside the outline or with its bed over the water | `a reach meets a body outside its outline or over its water` |
| a body left by a reach past the list's end | `a body is left by a reach there is not` |
| one reach leaving two bodies | `a reach leaves two bodies` |
| a reach flowing into the reach that leaves a body | `a reach flows into the reach that leaves a body` |
| an outline of fewer than three corners | `an outline of fewer than three corners` |
| a corner or a water elevation that is not a number, or a corner of no length | `a body of water that could not be` |
| two corners one after the other with one direction, the last and first among them | `an outline through one place twice running` |
| an outline that does not fit in half the sphere | `an outline wider than half the sphere` |
| an outline two of whose sides cross | `an outline that crosses itself` |
| two bodies whose outlines cross | `two bodies of water whose outlines cross` |
| more than `u32::MAX` − 16 reaches and bodies | `more reaches and bodies than a file counts` |
| counts in the description that are not the section's | `water that is not what its description counts` |
| a section named `water` of another kind | `a section named water that is no water` |
| an index of no tiles or of more than 1,024 a face side | `a tile index of no tiles or too many` |
| more pieces described than the description has bytes for | `a section in more pieces than it describes` |
| first numbers that do not begin at 0 and rise, or pieces of reaches or bodies where there are none | `pieces that do not follow one another` |
| a piece that holds another count than the first numbers say | `a piece that does not hold what it is said to` |
| a reach saying more points than its piece has bytes for, an outline more corners | `a reach of more points than its piece holds`, `an outline of more corners than its piece holds` |
| index bytes that are not, twice over, a start a tile and one more, rising to the count of the numbers after | `a tile index that is not one` |
| an index naming a reach or a body past the last | `a tile index naming one there is not` |
| on reading the whole: a reach stored as following another than the one bringing it the most water | `a reach said to follow another than brings it the most water` |
| `WaterReader` asked for a number past the last | `a reach or a body there is not` |

- An end of one side nearer than 1e-12 radians to another side's great circle touches it and
  does not cross it.
- Outlines are set against each other only where both run in or beside one tile of a grid of
  64 a face side, and an outline's sides each against each other.
- A reach or a body read by place is checked alone: a reach's points and bed, a body's
  outline, and that it is the bytes its piece says. What ties them together (that a reach
  ends where the next begins or in a body's water, no rings, no crossing outlines, the reach
  followed) is checked when the whole is read.

## Landforms

One section named `landforms` (`landforms::SECTION_NAME`), kind 5: lines where the ground does
something its cells' means cannot say, each of a kind the section names. Optional.

- **Kinds** are names the section lists, a line naming one by its place. A new kind is a new
  name and no new version. A point's top and foot mean what its kind says:

  | Kind | Constant | Top | Foot |
  |---|---|---|---|
  | `cliff` | `CLIFF` | the face's top | its foot, on the line's right |
  | `ridge` | `RIDGE` | the crest | the mean of the ground either side |
  | `valley floor` | `VALLEY_FLOOR` | the mean of the ground either side | the floor |

  A cliff's drop stands as a face where the cells spread it over their width. How far out a
  ridge's or valley's sides are taken is the writer's.
- **A line** is two or more points, three or more closed, on the curve through them (Curves,
  above), closed lines running on from the last point back to the first.
- **A point** is a direction, a top and a foot, the top no lower. Heights run straight between
  points.
- **A cliff's foot is on the right** walking along the line, seen from outside the planet
  (`Curve::right_at`). A ridge and a valley floor face both ways.
- **Left to the writer**: whether the heights agree with the ground's cells, whether lines
  cross, how close points are.

**The description**:

| Part | Bytes |
|---|---|
| lines | `u32` |
| points of every line | `u32` |
| the index's tiles a face side, 1 to 1,024 | `u32` |
| pieces of lines, `P`, 0 only where there are no lines | `u32` |
| kinds: a count, then each name | `u8`, then texts |
| the number of the first line of each piece, the first 0, rising | `P` × `u32` |
| for each piece, the index last: deflated length, inflated length | (`P` + 1) × 2 × `u32` |

A piece of lines, inflated, for each line:

| Part | Bytes |
|---|---|
| its points | `u32` |
| its kind | `u8` |
| 1 where it is closed, 0 where open | `u8` |
| then for each point: direction from the planet's middle | 3 × `f32` |
| the top's elevation, metres from sea level | `f32` |
| the foot's elevation, metres from sea level | `f32` |

The index piece, inflated, on a `CubeGrid` of the side the description says, as the water's
reaches' half of its index: for each tile where its lines begin, then where the last tile's
end, `(tiles + 1)` × `u32`, then the line numbers, each tile's rising. A tile lists every line
whose curve crosses it, found as a reach's are. A writer begins a new piece once the last holds
64 KiB.

**Refused, by the writer and on reading:**

| Refused | Error text |
|---|---|
| more than 255 kinds | `more landform kinds than a byte numbers` |
| a kind's name empty or named twice | `a landform kind that is empty or named twice` |
| a line naming a kind past the list | `a landform of a kind there is not` |
| a direction or height that is not a number, or a closed flag other than 0 or 1 | `a landform point that could not be` |
| a top under its foot | `a landform whose top lies under its foot` |
| fewer than two points, three closed | `a curve through too few points` |
| a direction of no length | `a curve's point with no direction` |
| one place twice running, a closed line's last and first among them | `a curve through one place twice running` |
| more lines or points than a `u32` counts | `more landform lines than a file counts`, `more landform points than a file counts` |
| points in the description that are not the lines' | `landforms that are not what their description counts` |
| a section named `landforms` of another kind | `a section named landforms that is no landforms` |
| a line saying more points than its piece has bytes for | `a landform line of more points than its piece holds` |
| `LandformReader` asked for a number past the last | `a landform line there is not` |

The index and the pieces are refused as the water's are, with the same texts.

## Point landforms

One section named `point landforms` (`point_landforms::SECTION_NAME`), kind 6: places where the
ground does something its cells round off, each of a kind the section names. Optional. Apart
from `landforms` so a reader that knows only the lines passes over it as `SectionKind::Other`.

- **Kinds** are names the section lists, a point naming one by its place, as for lines:

  | Kind | Constant | Marks |
  |---|---|---|
  | `summit` | `SUMMIT` | a ridge's high point |
  | `pass` | `PASS` | where a ridge dips lowest between two summits |

- **A point** is a kind, a direction and the elevation the place stands at.
- **Left to the writer**: whether the elevation agrees with the ground's cells, how close
  points are.

**The description**:

| Part | Bytes |
|---|---|
| points | `u32` |
| the index's tiles a face side, 1 to 1,024 | `u32` |
| pieces of points, `P`, 0 only where there are no points | `u32` |
| kinds: a count, then each name | `u8`, then texts |
| the number of the first point of each piece, the first 0, rising | `P` × `u32` |
| for each piece, the index last: deflated length, inflated length | (`P` + 1) × 2 × `u32` |

A piece of points, inflated, for each point:

| Part | Bytes |
|---|---|
| its kind | `u8` |
| direction from the planet's middle | 3 × `f32` |
| elevation, metres from sea level | `f32` |

The index piece, inflated, is laid out as the landforms' index, but a tile lists only the
points that lie in it (`CubeGrid::sample_containing`), each point in one tile. A reader after
the points near a place reads the tiles round it as well. A writer begins a new piece once the
last holds 64 KiB.

**Refused, by the writer and on reading:**

| Refused | Error text |
|---|---|
| more than 255 kinds | `more landform kinds than a byte numbers` |
| a kind's name empty or named twice | `a landform kind that is empty or named twice` |
| a point naming a kind past the list | `a point landform of a kind there is not` |
| a direction or elevation that is not a number, or a direction of no length | `a point landform that could not be` |
| more points than a `u32` counts | `more point landforms than a file counts` |
| a section named `point landforms` of another kind | `a section named point landforms that is no point landforms` |
| `PointLandformReader` asked for a number past the last | `a point landform there is not` |

The index and the pieces are refused as the water's are, with the same texts.

## The fields this crate names

No field is required. Each of these has a module giving its name, its description on a grid and
the stored number of a value.

| Field | Module | Stored | Layers | Value | Not known |
|---|---|---|---|---|---|
| `temperature` | `climate::temperature` | `I16` | 12, `Year` | stored × 0.1 `°C`, mean air temperature of the part | −32,768 |
| `rain` | `climate::rain` | `U16` | 12, `Year` | stored × 0.01 `mm/day`, mean rain of the part, snow as the water it melts to, a day being 86,400 s | 65,535 |
| `biome` | `biome` | `U8` | 1 | a kind: the biome whose name the field's `category_names` give the stored number | 0 |
| `root_depth` | `root_depth` | `U16` | 1 | stored × 0.01 `m`, the depth under the solid ground above which 95 % of the roots lie (D95) | 65,535 |
| `drains_to` | `drains_to` | `U32` | 1 | where the cell's water first meets the planet's water, below | `u32::MAX` − 2 |

A value that is not a number is stored as not known. A value past what the type holds is stored
as the nearest number that is not the one for not known.

**Drains to** lies on any grid. It is the routing its writer did, stored so that no reader
routes water over the cells' mean heights and comes to another answer than the file's
watercourses.

| Stored | Means | `DrainsTo` |
|---|---|---|
| under the water section's reach count | that reach | `Reach(number)` |
| the reach count and up, to `u32::MAX` − 16 | a body of standing water, its number after the reaches', as a reach stores what it flows into | `Body(number)` |
| `u32::MAX` (`TO_SEA`) | straight to the sea, or a cell of the sea | `Sea` |
| `u32::MAX` − 1 (`TO_SINK`) | ends on dry land without meeting a reach or a body | `Sink` |
| `u32::MAX` − 2 (`NO_DATA`) | not known | none |

- Reading a number takes the reach count of the file's water (`drains_to::drains_to(stored,
  reach_count)`, `drains_to::stored_number(Option<DrainsTo>, reach_count)`).
- A reach's watershed is the cells that drain to it and to every reach and body above it. A
  basin is the watershed of a reach that flows into nothing or of a body nothing leaves.
- The file does not check the field against its water.

**Biome** lies on any grid, the ground's for a writer that knows it that finely. A reader
matches a stored number by the name the file lists for it (`biome::BiomeNumbers`) and never by
this crate's order, so the list may grow or be reordered. A name the reader does not know is
not known.

**Root depth** lies on any grid, as biome does. It is counted down from the solid ground, as a
column's strata are, so a reader sets it against the strata's tops. D95 stands in for how far
down roots bind the soil; sparse deeper roots are not said. How strongly roots hold is not in
the file: a reader says it from the biome.

**Climate** lies on a grid of its own, coarser than the ground's. The twelve layers are equal
parts of the year, the first beginning `first_start_year_fraction` of a year after the northern
winter solstice. Rain is a rate, so a reader multiplies by its own part's seconds. A writer
whose source is in calendar months spreads them onto the equal parts: a February total read as
a rate over a twelfth comes back 7.8 % high and a 31 day month 1.8 % low (worked out).

**The Köppen-Geiger class** is not stored. `climate::koppen` works it out of a year of
temperature and rain by the criteria of Beck et al. 2018 (Scientific Data 5, 180214, table 2):

- A part of the year stands for a month. Its rain is taken as the depth the rate lays down in a
  twelfth of Earth's year, 365.25 / 12 days, so the thresholds are Earth's.
- Summer is the warmer of the two half years centred on the solstices, by the place's own
  temperatures. A part belongs to the half its middle falls in. On Earth's calendar the halves
  are April to September and October to March.
- Arid is tested first, then tropical, then polar, then temperate against cold. A dry place
  whose warmest month is at or under 10 °C is so arid and not polar.
- A year that meets both the dry summer and the dry winter rule has a dry winter where summer's
  rain is the greater and a dry summer otherwise.
- Those two rules are Peel et al. 2007 (Hydrol. Earth Syst. Sci. 11, 1633-1644, section 2),
  whose table Beck's follows: "the B climates must be identified first", and "Cw assigned if
  the summer precipitation was greater than the winter precipitation", for Ds and Dw as well.
- Thirty classes, `koppen::Class`, in Beck's order: `Af`, `Am`, `Aw`, `BWh`, `BWk`, `BSh`,
  `BSk`, `Csa`, `Csb`, `Csc`, `Cwa`, `Cwb`, `Cwc`, `Cfa`, `Cfb`, `Cfc`, `Dsa`, `Dsb`, `Dsc`,
  `Dsd`, `Dwa`, `Dwb`, `Dwc`, `Dwd`, `Dfa`, `Dfb`, `Dfc`, `Dfd`, `ET`, `EF`.

## The lists

**Materials**, `material::Material`, the list in `format/src/material_list.rs`: 179. The rocks of
Wikipedia's List of rock types as it stood on 2026-12-12, each under one name, with `rock salt`,
`gypsum` and `peat`, `ice`, and `air`. Lower case with spaces: `granite`,
`alkali feldspar granite`, `rock salt`. Each has a `MaterialFamily`: `Plutonic`, `Volcanic`,
`Clastic`, `ChemicalOrOrganic`, `Metamorphic`, `Ice`, `Gas`. No material is liquid water.

**Forms**, `material::Form`, 22, stored by name:

| Group | Test | Forms |
|---|---|---|
| rock | | `solid` |
| loose ground | `Form::is_loose` | `boulders`, `gravel`, `sand`, `silt`, `clay`, `mixed sizes` |
| soil, twelve textures | `Form::is_soil` | `soil sand`, `loamy sand`, `sandy loam`, `loam`, `silt loam`, `soil silt`, `sandy clay loam`, `clay loam`, `silty clay loam`, `sandy clay`, `silty clay`, `soil clay` |
| ice | `Form::is_ice` | `ice`, `snow` |
| air | `Form::is_gas` | `gas` |

**Settings**, `material::Setting`, stored by number: 1 `ridge`, 2 `craton`, 3 `arc`, 4 `rift`,
5 `shallow sea`, 6 `shelf`, 7 `deep sea`, 8 `land`, 9 `wedge`.

**Events**, `material::Event`, stored by number: 1 `nothing`, 2 `folded`, 3 `sheared`,
4 `stretched`, 5 `sutured`, 6 `underthrust`. `nothing` is a known answer; 0 is not known.

**Biomes**, `biome::Biome`, 15, stored by name: the fourteen terrestrial biomes of Olson et al.
2001 under their own names in lower case, in the order Ecoregions 2017 numbers them, then `rock
and ice`:

1. `tropical and subtropical moist broadleaf forests`
2. `tropical and subtropical dry broadleaf forests`
3. `tropical and subtropical coniferous forests`
4. `temperate broadleaf and mixed forests`
5. `temperate conifer forests`
6. `boreal forests or taiga`
7. `tropical and subtropical grasslands, savannas and shrublands`
8. `temperate grasslands, savannas and shrublands`
9. `flooded grasslands and savannas`
10. `montane grasslands and shrublands`
11. `tundra`
12. `mediterranean forests, woodlands and scrub`
13. `deserts and xeric shrublands`
14. `mangroves`
15. `rock and ice`

## Limits

| Limit | Value |
|---|---|
| the directory, inflated | 64 MiB (`MAX_DIRECTORY_BYTES`, 1 << 26) |
| a block's side | 1,024 cells (`MAX_BLOCK_SIDE`) |
| strata in a column | 255 (`MAX_STRATA`) |
| materials, and forms, in a file | 255 each |
| bands | 255 |
| a piece's length, in the file and inflated | `u32` each |
| a text | 65,535 bytes |

The directory bounds a planet's blocks (worked out, not measured):

- The directory lists two `u32` a piece, so a ground has at most 8,388,608 pieces: about
  2.79 million blocks of a surface and two bands.
- With blocks of 64 a side, a face of 32,768 cells fits and one of 65,536 does not.
- A field lists one piece a block, 8 bytes each: 786,432 bytes a field at 8,192 a face and
  12.6 MB at 32,768. Beside the ground's 37.7 MB at 32,768 a face, two fields on that grid fit
  under the 64 MiB and a third does not.
- `PlanetWriter::begin_ground` and `begin_field` refuse a section whose list, with the lists of
  every section begun before it, would pass the limit, before any of its blocks is written:
  `more pieces than a directory can list`.

## The crate

Every item is reached through its module, `wildeplanet_format::<module>::<item>`. Nothing is
re-exported at the crate root.

| Module | Holds |
|---|---|
| `cube` | `Face`, `CubeGrid` |
| `curve` | `Curve`, a line through points on the sphere |
| `blocks` | how a grid is cut into blocks: `BlockLayout`, `BlockId`, `Tile` |
| `planet` | the container: `PlanetWriter`, `PlanetReader` |
| `ground` | the ground section: layout, reading, writing |
| `columns` | strata and columns in memory |
| `material` | the lists |
| `field` | the field section |
| `orbit` | the orbit section and `Orbit` |
| `water` | the water section, `Water`, `WaterBody`, `ReachCurves` and `WaterReader` |
| `landforms` | the landforms section, `Landforms`, `LandformLine` and `LandformReader` |
| `point_landforms` | the point landforms section, `PointLandforms`, `PointLandform` and `PointLandformReader` |
| `drains_to` | the `drains_to` field and `DrainsTo` |
| `climate` | the `temperature` and `rain` fields, and `climate::koppen` |
| `biome` | the `biome` field and `Biome` |
| `root_depth` | the `root_depth` field |
| `planet_ground` | a whole planet's ground held at once |
| `read_at` | `ReadAt`, what `GroundReader` reads from |
| `test_planet` | the test planet |

### `cube`

| Item | Gives |
|---|---|
| `Face::ALL`, `.index()`, `.normal()`, `.axes()`, `Face::from_direction(DVec3)` | the six faces, their order and directions |
| `CubeGrid::new(cells_per_side)`, `.cells_per_side()`, `.sample_count()` | a grid |
| `CubeGrid::power_of_two_side_for(radius_m, max_cell_width_m)` | the coarsest power of two grid whose cells are no wider |
| `.max_cell_width_m(radius_m)` | the widest cell's width |
| `.sample_index(face, row, column)` | the sample's place in grid order |
| `.sample_at(index)` | the face, row and column of the sample at a place in grid order. Panics past the last |
| `.sample_direction(face, row, column)`, `.direction_at(face, u, v)` | a direction from the centre |
| `.directions_at(face, us, vs)` | `direction_at` for every `(us[i], vs[j])`, bit for bit, at `j * us.len() + i`; each coordinate's sine and cosine once |
| `.face_and_coordinates(dir)`, `.face_coordinates(face, dir)` | the face and `(u, v)` a direction falls at |
| `.sample_containing(dir)` | the `(face, row, column)` of the cell a direction falls in |
| `.cell_solid_angle(row, column)`, `.coordinate_angle_rad(coordinate)` | a cell's solid angle; a coordinate's angle from the face's middle |
| `.wrapped_sample(face, row: i64, column: i64)` | the stored `(face, row, column)` at a place that may run off the face |
| `.samples_meeting_at_corner(face, row, column)` | the sample indices of the cells meeting at a cell corner, rising: four, or three at a corner of the cube, the same from every face |

### `curve`

| Item | Gives |
|---|---|
| `place_between(before, from, to, after, share)` | a place on the curve through four points, a unit `DVec3` |
| `mirrored_through(end, neighbour)` | the point taken to lie before an open curve's end |
| `Curve::new(&[DVec3], is_closed)` | a curve through directions, made unit length |
| `.points()`, `.is_closed()`, `.segment_count()` | its points; whether it closes; its stretches between points, one more closed than open |
| `.place_at(segment, share)` | a place on a segment. Panics for a segment past the curve |
| `.right_at(segment, share)` | the unit direction square to the curve on its right seen from outside, level with the sphere. Worked from the curve 1e-6 of a segment either side (`TANGENT_SHARE_STEP`). Panics for a segment past the curve |

### `blocks`

| Item | Gives |
|---|---|
| `DEFAULT_BLOCK_SIDE`, `MAX_BLOCK_SIDE` | 64, 1,024 |
| `BlockLayout { grid, block_side }`, `BlockLayout::new(grid)`, `.with_block_side(block_side)` | a grid and its blocks; the default blocks; the same grid cut another way |
| `.blocks_per_side()`, `.block_count()`, `.cells_per_block()` | counts |
| `.block_ids()`, `.block_cells(BlockId)` | blocks in file order; a block's cells' `(row, column)` on its face |
| `.block_and_cell_index(face, row, column)` | a cell's block and its place in the block |
| `.block_index(BlockId)` | a block's place in file order |
| `.tile_parts(Tile)` | the blocks a tile reaches, each a `TilePart { block, rows, columns }` of the tile's cells in it |
| `BlockId { face, row, column }` | a block, by row and column among its face's blocks |
| `Tile { face, level, row, column }` | 2^`level` cells a side, its row and column counting tiles of its own level. Level 0 is one cell |

### `planet`

| Item | Does |
|---|---|
| `MAGIC`, `VERSION` | the file's first 8 bytes; 4 |
| `read_version(impl Read)` | the version a file says |
| `Header { name, seed, radius_m }` | what precedes the sections |
| `SectionKind::{Field, Ground, Orbit, Water, Landforms, PointLandforms, Other(u8)}` | a section's kind |
| `DirectoryEntry { name, kind, inflated_len, deflated_len }` | a section as listed |
| `PlanetWriter::begin(to, &Header)` | starts a file |
| `.write_field(&Field)` | writes a field held whole |
| `.begin_field(FieldDescription)` | opens a field, giving a `FieldWriter` |
| `.begin_ground(GroundLayout)` | opens the ground, giving a `GroundWriter` |
| `.finish()` | writes the directory and tail, giving back the writer |
| `PlanetReader::open(impl Read + Seek)` | reads the header and directory, no section |
| `.header`, `.entries()`, `.entry(name)` | what it holds |
| `.read_field(name)`, `.field_description(name)` | a field held whole, or its description alone; `None` where there is no such field |

A writer refuses a second section of one name, a section opened inside another, a section
whose list would overfill the directory with those before it, and finishing with a section open.
After a failed write it refuses every later call, whatever the call: `a planet whose writing
failed`.

### `ground`

**Layout.**

| Item | Gives |
|---|---|
| `SECTION_NAME`, `DEFAULT_FIRST_BAND_DEPTH_M` | `"ground"`, 100.0 |
| `GroundLayout { blocks, band_tops_m, recorded_traits, names }` | how a ground is cut, `blocks` a `BlockLayout` |
| `GroundLayout::new(grid, recorded_traits)`, `.with_block_side(block_side)`, `.grid()` | the default layout; the same with other blocks; its grid |
| `.accepts(&Columns)` | whether columns number by its names and record its traits |
| `.band_count()`, `.band_of(top_depth_m)`, `.band_count_above(depth_m)` | bands; the band a top falls in; the bands a depth reaches |

**Reading.** `GroundReader` opens from any `ReadAt`, reads the description once and holds only
where each piece lies. Every read is through `&self`, so threads read different blocks at once. It
keeps no blocks.

| Call | Gives | Inflates |
|---|---|---|
| `GroundReader::open(from)` | the reader | the directory |
| `.header()`, `.layout()` | the header; the layout | nothing |
| `.piece_sizes()` | `Vec<PieceSizes { deflated_bytes, inflated_bytes }>`: surfaces, then each band, over every block | nothing |
| `.read_surface(BlockId)` | `Surface { elevation_m, ice_depth_m, is_sea }` | the surface |
| `.is_empty_from_band(BlockId, band)` | whether the block has no strata in the band nor any deeper | nothing |
| `.read_band(BlockId, band)` | `Band { columns, has_deeper_strata }` | that band |
| `.read_block(BlockId, Depth)` | a `Patch` of the whole block | the surface and the bands the depth reaches, skipping empty ones |
| `.read_tile(Tile, Depth, on_patch)` | the tile's cells as one `Patch` a block, in block order, to `on_patch` | the same, for each block |

- `Depth::Surface`: no strata. `Depth::DownToM(m)`: the ice, and each stratum whose top lies less
  than `m` under the solid ground; at 0 or less, the ice alone.
  `Depth::Full`: every stratum.
- `Patch { face, first_row, first_column, row_count, column_count, surface, columns }`:
  `columns` is `None` at `Depth::Surface`.
- A band of no bytes reads as every cell with no strata and nothing deeper.

**Writing.**

| Call | Does |
|---|---|
| `PlanetWriter::begin_ground(layout)` | opens the ground |
| `Block::new(&layout)`, `.clear()` | a block of no cells; empties it, keeping its room |
| `Block::push(elevation_m: i16, is_sea: bool, ColumnState, &[Stratum])` | adds the next cell |
| `Block::push_column(elevation_m: i16, is_sea: bool, Column)` | adds the next cell from a column held already |
| `Block::deflate()` | the block's pieces deflated, a `DeflatedBlock`; runs on any thread |
| `GroundWriter::write_block(&DeflatedBlock)` | writes the next block in `BlockLayout::block_ids` order |
| `GroundWriter::write_every_block(fill_block)` | calls `fill_block(BlockId, &mut Block)` for every block, filling and deflating across threads a batch at a time, and writes them in order |
| `GroundWriter::layout()`, `GroundWriter::finish()` | the layout; closes the ground |

| Refused | Error text |
|---|---|
| a cell past the block's | `more cells than a block holds` |
| a column numbered by other names or recording other traits | `a column numbered by other names or recording other traits than its planet's` |
| deflating a block short of its cells | `a block short of its cells` |
| a block gathered for another layout | `a block of another layout` |
| a block past the last | `more blocks than the planet has` |
| `write_every_block` after a block was written | `write_every_block after a block was written` |
| `finish` short of the blocks | `the ground is short of its blocks` |
| a piece over `u32::MAX` bytes | `a block's piece too long to store` |

### `columns`

| Item | Is |
|---|---|
| `MAX_STRATA` | 255 |
| `Stratum { material, form, traits, thickness_m, age_my, setting, event, event_age_my, strain, bed }` | one stratum; each unknown is `None`; `bed` an `Option<NonZeroU32>` |
| `ColumnState { bend, eroded_thickness_m, erosion_rate_m_per_my }` | what a column holds beside its strata |
| `Strain { log_shortening_along, log_shortening_across, axis }`, `Bend { curvature_along_per_m, curvature_across_per_m, axis }` | as above |
| `Traits { stony, carbon, rust, spare }`, `Traits::MAX`, `Traits::from_byte(u8)` | a stratum's traits |
| `RecordedTraits { stony, carbon, rust }` | which traits a file records |
| `NameTable::new(materials, forms)`, `NameTable::known()` | a file's names; every name the crate knows |
| `NameTable::materials()`, `.forms()`, `.material_name(u8)`, `.form_name(u8)`, `.is_ice_form(u8)`, `.is_gas_form(u8)` | names by stored number |
| `Columns` | columns as stored: counts, then each stratum value as an array |
| `Column` | one column of a `Columns` |

`Columns`:

| Call | Gives |
|---|---|
| `Columns::new(Arc<NameTable>, RecordedTraits)`, `.clear()`, `.reserve(columns, strata)` | |
| `.push(ColumnState, &[Stratum])` | adds a column |
| `.len()`, `.is_empty()`, `.strata_len()`, `.names()`, `.recorded_traits()` | |
| `.column(index)`, `.iter()` | a `Column`; every column |
| `.starts()` | where each column's strata begin, and one more for the end, `&[u32]` |
| `.materials()`, `.forms()`, `.traits()`, `.settings()`, `.events()` | stored numbers, `&[u8]` |
| `.thicknesses_m()`, `.ages_my()`, `.event_ages_my()`, `.log_shortenings_along()`, `.log_shortenings_across()` | per stratum, `&[f32]` |
| `.strain_axes()` | per stratum, `&[[f32; 3]]` |
| `.beds()` | per stratum, `&[u32]`, 0 for no bed |
| `.curvatures_along_per_m()`, `.curvatures_across_per_m()`, `.eroded_thicknesses_m()`, `.erosion_rates_m_per_my()` | per column, `&[f32]` |
| `.bend_axes()` | per column, `&[[f32; 3]]` |

`push` refuses over 255 strata (`more strata than a column holds`), a material or form the names
do not list (`a material the planet does not name`, `a form the planet does not name`), a
thickness of 0 or under (`a stratum of thickness nought or under`: a stratum of no thickness is
no stratum), and air that is the column's first
stratum (`a column that begins with air`), its last (`a column that ends in air`) or of unknown
thickness (`air of no known thickness`). Reading does not check thickness or air again: a file
another writer made is read as stored.

`Column`: `.len()`, `.is_empty()`, `.strata_range()`, `.state()`, `.stratum(index_from_top)`,
`.strata()`, `.material_name(index_from_top)`, `.form_name(index_from_top)`,
`.ice_strata_count()`, `.ice_depth_m()`, `.whole_ice_depth_m()`. `.stratum` and the name calls panic for an index
past the column's strata.

### `material`

| Item | Gives |
|---|---|
| `Material::ALL`, `Material::<NAME>` constants, `.name()`, `.family()`, `Material::from_name` | the materials |
| `MaterialFamily` | a material's family |
| `Form::ALL`, `.name()`, `Form::from_name`, `.is_soil()`, `.is_loose()`, `.is_ice()`, `.is_gas()` | the forms |
| `Setting`, `Event`: `ALL`, `.name()`, `from_name`, `.number()`, `from_number(u8)` | stored by number from 1; `from_number` gives `None` for 0 and past the last |

### `field`

| Item | Gives |
|---|---|
| `StoredType::{U8, I16, U16, F32, U32}`, `.size_bytes()` | the stored type |
| `StoredType::stored_number_of(value, scale, offset, no_data)` | the number the type stores for a value: `no_data` for `None` and for what is not a number, else (value − offset) / scale, rounded and held within the type short of `no_data` for the whole types. Panics for `None` with no `no_data` |
| `LayerNames::{Plain, Year { first_start_year_fraction }, Named(Vec<String>)}` | what the layers are |
| `FieldDescription { name, blocks, layer_count, stored_type, scale, offset, no_data, unit, layer_names, category_names }` | the description, `blocks` a `BlockLayout` |
| `FieldDescription::plain(name, grid, stored_type)` | one layer, scale 1, offset 0, the default blocks |
| `FieldDescription::measure(name, grid, stored_type, unit, scale, no_data)` | one layer of a measure in a unit, with a number for no data |
| `.with_block_side(block_side)`, `.grid()` | the same field in other blocks; its grid |
| `.value_count()`, `.block_value_count()` | stored numbers in the field and in a block |
| `.value_of(stored_number)`, `.stored_number_of(value)` | the value a stored number stands for, `None` for no data; the reverse, by `StoredType::stored_number_of` |
| `Values::{U8, I16, U16, F32, U32}`, `.stored_type()`, `.len()`, `.is_empty()`, `.stored_number(index)`, `.gather(indices)` | stored numbers, layer after layer; one of them; those at some places |
| `Field::new(description, values)`, `.description()`, `.values()` | a field held whole, each layer in grid order |
| `.value(layer, sample)` | a value, `None` for no data, panicking past its layers or samples |
| `.block_values(BlockId)` | one block's values as the file stores them |

**Reading.** `FieldReader` opens from any `ReadAt`, reads the description once and holds only
where each block lies. Every read is through `&self`.

| Call | Gives |
|---|---|
| `FieldReader::open(from, name)` | the reader, `None` where the file has no field so named |
| `.description()` | the description |
| `.read_block(BlockId)` | the block's `Values`: layer after layer, each in the block's cell order |
| `.read_tile(Tile, on_patch)` | the tile's cells as one `FieldPatch { face, first_row, first_column, row_count, column_count, values }` a block, in block order, each layer row by row |
| `.read_field()` | the whole `Field` |
| `.read_sampled(cells_per_side)` | a `Field` on a grid that wide, or the field's own if no wider: each sample holds the field's stored numbers at the sample's middle, in every layer. Holds a block a thread, never the field. Needs a reader threads can share |

**Writing.**

| Call | Does |
|---|---|
| `PlanetWriter::begin_field(description)` | opens the field |
| `FieldWriter::write_block(&Values)` | writes the next block in `BlockLayout::block_ids` order |
| `FieldWriter::write_every_block(block_values)` | calls `block_values(BlockId)` for every block, deflating across threads a batch at a time, and writes them in order |
| `FieldWriter::description()`, `FieldWriter::finish()` | the description; closes the field |

| Refused | Error text |
|---|---|
| a block's values of another type or count | `a block's values are not those a block of its field holds` |
| a block past the last | `more blocks than the field has` |
| `write_every_block` after a block was written | `write_every_block after a block was written` |
| `finish` short of the blocks | `the field is short of its blocks` |
| more pieces than the directory lists, with every section before | `more pieces than a directory can list` |

### `orbit`

| Item | Does |
|---|---|
| `SECTION_NAME` | `orbit` |
| `Orbit { axial_tilt_rad, day_s, year_s }` | how the planet turns and goes round its star |
| `Orbit::EARTH` | 23.44°, 86,400 s, 365.25 days of 86,400 s |
| `.validate()` | refuses what the file refuses |
| `PlanetWriter::write_orbit(&Orbit)` | writes the section, refusing a second |
| `PlanetReader::orbit()`, `Orbit::read_at(&impl ReadAt)` | the file's orbit, `None` where it has none |

### `water`

| Item | Does |
|---|---|
| `SECTION_NAME` | `water` |
| `ReachPoint { direction, bed_elevation_m, flow_m3_per_s }` | a point a reach runs through |
| `Reach { points, downstream }` | a line of points from upstream down, and what it flows into |
| `Downstream::{Nothing, Reach(u32), Body(u32)}` | what a reach flows into, a reach or a body by its place in the list |
| `WaterBody { outline, water_elevation_m, outlet }` | a body of standing water: its outline's corners, its water's height and the reach that leaves it |
| `.contains(direction)` | whether a place lies inside the outline |
| `innermost_body_containing(bodies with their numbers, direction)` | the number of the body whose water a place has, `None` inside none |
| `Water { reaches, bodies }` | every reach and every body |
| `.body_at(direction)` | `innermost_body_containing` over every body |
| `.point_count()` | the points of every reach summed |
| `.validate()` | refuses what the file refuses |
| `.curves()` | the `ReachCurves` of water that `validate` takes |
| `ReachCurves::curve(reach)` | one reach's `ReachCurve`. Panics for a reach there is not |
| `ReachCurves::segment_count(reach)` | a reach's stretches between points |
| `ReachCurves::place_at(reach, segment, share)` | `curve(reach).place_at(segment, share)` |
| `ReachCurve::points()`, `.segment_count()` | the reach's points; its stretches between points |
| `ReachCurve::place_at(segment, share)` | a `ReachPlace { direction: DVec3, bed_elevation_m, flow_m3_per_s }` in `f64`. Panics for a segment there is not |
| `DEFAULT_INDEX_CELLS_PER_SIDE`, `MAX_INDEX_CELLS_PER_SIDE` | 128; 1,024 |
| `PlanetWriter::write_water(&Water, index_grid)` | writes the section with its index on that `CubeGrid` |
| `PlanetReader::water()` | the file's water whole, `None` where it has none |
| `WaterReader::open(impl ReadAt)` | reads the index and no reach or body, `None` where the file has no water section. Holds 8 bytes a tile and 4 a listing |
| `.reach_count()`, `.body_count()`, `.index_grid()` | how many reaches; how many bodies; the index's `CubeGrid` |
| `.bodies_near(face, row, column)` | the numbers of the bodies any of whose inside lies in or beside a tile of the index, rising. Panics for a tile off its face |
| `.bodies(&[u32])` | those `WaterBody`s in the order asked, inflating each piece once |
| `.body_at(direction)` | the number and the body `Water::body_at` gives, reading only the bodies near the place's tile |
| `.reaches_near(face, row, column)` | the numbers of the reaches in or beside a tile of the index, rising. Panics for a tile off its face |
| `.reaches(&[u32])` | those `Reach`es in the order asked, inflating each piece once |
| `.curves(&[u32])` | their `ReachCurve`s, equal to `Water::curves()`'s, reading also the reach each flows into and the one it follows |

### `landforms`

| Item | Does |
|---|---|
| `SECTION_NAME`, `CLIFF`, `RIDGE`, `VALLEY_FLOOR` | `landforms`; `cliff`, `ridge`, `valley floor` |
| `LandformPoint { direction, top_elevation_m, foot_elevation_m }`, `.place()` | a point of a line; its unit direction |
| `LandformLine { kind, is_closed, points }` | a line of one kind, by its place in the kinds |
| `.curve()` | the `Curve` it runs on. Panics for a line `validate` refuses |
| `Landforms { kinds, lines }` | the kinds' names and every line |
| `.kind_number(name)` | a kind's place in `kinds`, `None` for one not named |
| `.validate()` | refuses what the file refuses |
| `PlanetWriter::write_landforms(&Landforms, index_grid)` | writes the section with its index on that `CubeGrid` |
| `PlanetReader::landforms()` | the file's landforms whole, `None` where it has none |
| `LandformReader::open(impl ReadAt)` | reads the index and no line, `None` where the file has no landforms section. Holds 4 bytes a tile and 4 a listing |
| `.line_count()`, `.kinds()`, `.index_grid()` | how many lines; the kinds' names; the index's `CubeGrid` |
| `.lines_near(face, row, column)` | the numbers of the lines in or beside a tile of the index, rising. Panics for a tile off its face |
| `.lines(&[u32])` | those lines in the order asked, inflating each piece once |

### `point_landforms`

| Item | Does |
|---|---|
| `SECTION_NAME`, `SUMMIT`, `PASS` | `point landforms`; `summit`, `pass` |
| `PointLandform { kind, direction, elevation_m }`, `.place()` | a point of one kind, by its place in the kinds; its unit direction |
| `PointLandforms { kinds, points }` | the kinds' names and every point |
| `.kind_number(name)` | a kind's place in `kinds`, `None` for one not named |
| `.validate()` | refuses what the file refuses |
| `PlanetWriter::write_point_landforms(&PointLandforms, index_grid)` | writes the section with its index on that `CubeGrid` |
| `PlanetReader::point_landforms()` | the file's point landforms whole, `None` where it has none |
| `PointLandformReader::open(impl ReadAt)` | reads the index and no point, `None` where the file has no point landforms section. Holds 4 bytes a tile and 4 a point |
| `.point_count()`, `.kinds()`, `.index_grid()` | how many points; the kinds' names; the index's `CubeGrid` |
| `.points_in(face, row, column)` | the numbers of the points in a tile of the index, rising. Panics for a tile off its face |
| `.points(&[u32])` | those points in the order asked, inflating each piece once |

### `climate`

| Item | Gives |
|---|---|
| `YEAR_PART_COUNT` | 12, the layers of a climate field |
| `temperature::NAME`, `UNIT`, `SCALE_C`, `NO_DATA` | `temperature`, `°C`, 0.1, `i16::MIN` |
| `temperature::description(grid, first_start_year_fraction)` | the field's `FieldDescription` |
| `temperature::stored_number(Option<f64>)` | the stored `i16` for degrees Celsius, `NO_DATA` for `None` and for what is not a number, held within what the type holds |
| `rain::NAME`, `UNIT`, `SCALE_MM_PER_DAY`, `NO_DATA`, `DAY_S` | `rain`, `mm/day`, 0.01, `u16::MAX`, 86,400.0 |
| `rain::description(grid, first_start_year_fraction)` | the field's `FieldDescription` |
| `rain::stored_number(Option<f64>)` | the stored `u16` for millimetres a day, `NO_DATA` for `None` and for what is not a number, held within 0 and what the type holds |
| `koppen::Class`: `ALL`, `.name()`, `Class::from_name`, `.group()` | the thirty classes; `koppen::Group::{Tropical, Arid, Temperate, Cold, Polar}` |
| `koppen::Year { celsius, rain_mm_per_day, first_start_year_fraction }`, `.class()` | a place's mean year and its class |
| `koppen::classes(&Field, &Field)` | the class of every sample of a temperature and a rain field, in grid order, `None` where either is not known in any part |

`koppen::classes` refuses a field that is not `temperature` or `rain` by name, unit, twelve
layers and `Year` (`a field given for classing is not a year of temperature or of rain`), and two not
on one grid from one start of the year (`the temperature and the rain are not on one grid from
one start of the year`).

### `biome`

| Item | Gives |
|---|---|
| `Biome`: `ALL`, `.name()`, `Biome::from_name` | the biomes |
| `NAME`, `NO_DATA` | `biome`, 0 |
| `description(grid)` | the field's `FieldDescription`, its `category_names` the biomes' names in `Biome::ALL`'s order |
| `stored_number(Option<Biome>)` | the stored `u8` in a field of `description`, `NO_DATA` for `None` |
| `BiomeNumbers::new(&FieldDescription)`, `.biome(stored_number)` | the biome a stored number names by the names the file lists: `None` for 0, for a name not known and for a number past the list |

### `root_depth`

| Item | Gives |
|---|---|
| `NAME`, `UNIT`, `SCALE_M`, `NO_DATA` | `root_depth`, `m`, 0.01, `u16::MAX` |
| `description(grid)` | the field's `FieldDescription` |
| `stored_number(Option<f64>)` | the stored `u16` for a depth in metres, `NO_DATA` for `None` and for what is not a number, held within 0 and 655.34 m |

### `planet_ground`

`PlanetGround` holds every cell's elevation, sea bit and column in grid order.

| Item | Does |
|---|---|
| `SEA_LEVEL_M` | 0, where the sea stands |
| `PlanetGround::new(header, layout, elevation_m, is_sea, columns)` | refuses arrays not one a cell, or columns the layout does not accept |
| `PlanetGround::from_solid_elevations(header, grid, recorded_traits, &[i16], is_sea: Vec<bool>, column_under)` | default layout; a column's top is its solid ground plus its top ice |
| `.with_layout(layout)` | the same ground cut another way |
| `.write(impl Write)` | a file of the ground alone |
| `PlanetGround::read(impl Read + Seek)`, `PlanetGround::read_at(impl ReadAt)` | the whole ground |
| `PlanetGround::read_sampled(impl ReadAt + Sync, cells_per_side)` | a ground on a grid that wide, or the planet's own if no wider: each cell holds the planet's elevation and column at the cell's middle, no blend. Holds a block a thread and the columns taken, never the planet. Inflates every block a cell's middle falls in |
| `.header`, `.grid()`, `.layout()`, `.columns()` | |
| `.elevation_m(sample)` | the column's top, `i16` |
| `.is_sea(sample)` | whether the cell is sea |
| `.solid_elevation_m(sample)` | the top less the column's ice strata, `f32` |

### `read_at`

| Item | Is |
|---|---|
| `ReadAt` | `read_exact_at(&self, &mut [u8], offset: u64)`, `len(&self)` |
| implemented for | `File`, `[u8]`, `Vec<u8>`, `&R`, `Arc<R>` |
| `LockedSeekReader::new(impl Read + Seek)` | a `ReadAt` over a seeking reader, one thread at a time behind a lock |

### `test_planet`

A planet for testing readers: noise over a sea at 0, the beds of one of six provinces under every cell, worn, bent
and strained as the ground's shape says, with a soil only land has, under an orbit, with the
climate the orbit and the ground give and the biome and root depth that climate grows.

| Item | Does |
|---|---|
| `column(direction, seed, radius_m, grid, Option<Biome>)` | the `ColumnState` and the strata below, from the top down, with the soil of the biome if one is given. Wear, bend and strain come from the broad ground alone, the same on every grid |
| `solid_elevation_m(direction, seed, grid)` | solid ground height, `i16` metres, below |
| `is_under_sea(solid_elevation_m: i16)` | whether the test planet marks a cell sea: every cell whose ground is under 0, joined to the rest or not |
| `planet(name, seed, radius_m, grid, &Orbit)` | the planet's ground as a `PlanetGround`, its soil that of the orbit's climate. Refuses what `Climate::new` refuses |
| `routed_water(seed, radius_m, &Climate, ground_grid)` | a `RoutedWater { water, drains_to }`: the planet's `Water` and the `drains_to` field of it, below |
| `landforms(seed, radius_m, ground_grid)` | the planet's `Landforms`: its cliffs, ridges and valley floors, below |
| `point_landforms(&Landforms, radius_m)` | the `PointLandforms` on those ridges: summits and passes, below |
| `write(name, seed, radius_m, grid, &Orbit, to)` | a file of the orbit, the water, `drains_to`, the landforms, the point landforms, that ground, `temperature`, `rain`, `biome` and `root_depth`, the ground and the last two a block at a time, never holding the planet |
| `climate::Climate::new(seed, &Orbit, ground_grid)` | the climate, on a grid of 128 cells a face or the ground's if narrower |
| `.grid()`, `.temperature_field()`, `.rain_field()` | the climate grid and the two fields on it |
| `.years(direction, elevation_m)` | the `koppen::Year` on ground that high and the one at sea level under it |
| `.vegetation(direction, solid_elevation_m)` | `Vegetation { biome, root_depth_m }`, `None` under the sea |
| `.biome(direction, solid_elevation_m)` | that vegetation's biome |
| `climate::FIRST_START_YEAR_FRACTION` | 0.0: the year's parts are counted from the northern winter solstice |

`write` and `Climate::new` refuse an orbit the file refuses and a year of fewer than 10 days
(`a year too few days long for a climate`).

**The ground's height** is layers of value noise, each twice as fine and half as strong as the
one before, the widest swinging over one radius.

- **Broad ground.** The first `BROAD_OCTAVES` (5) layers, summed to reach about `RELIEF_M`
  (7,000 m) over and under the sea at most, the same for a seed on every grid. The finest
  swings over a sixteenth of the radius.
- **Detail.** The layers after those, down to the finest that swings over `MIN_WAVELENGTH_CELLS`
  (2) of the grid's cells: 9 layers in all at 1,024 a face, 13 at 16,384, none past the broad
  ones at 64 or fewer. Each is `DETAIL_STRENGTH` (6) times its place in the ladder, times a
  roughness rising smoothly from `PLAINS_ROUGHNESS` (0.05) where the broad ground is at the sea
  or under it to all of it at `MOUNTAIN_HEIGHT_M` (3,000 m).
- The heights do not change with the radius, so a wider planet's slopes are gentler. Each grid
  has its own detail, and the climate (128 a face) and the water (512 a face) are worked out on
  their own grids' ground.
- Measured with `relief_summary` at 333,772 m and 16,384 a face, 393,216 places: heights
  −4,830 to 5,635 m. Median slopes between neighbouring cells, and the slope 99 % are gentler
  than: under the sea 2.6° and 6.6°, 0 to 1,000 m 3.0° and 10.3°, 1,000 to 2,000 m 8.0° and
  24.7°, 2,000 to 3,000 m 13.4° and 33.6°, over 3,000 m 15.7° and 36 to 37°.

**The water**, worked out on a grid of `ROUTING_CELLS_PER_SIDE` (512) cells a face or the
ground's if narrower, so a wider ground has the same rivers and lakes.

- Each land cell drains to one of its 8 neighbours (7 at a cube corner), found by flooding
  inward from the sea, lowest ground first (priority flood). Every land cell reaches the sea.
- The flood stands over a cell where it had to rise over the cell's ground to reach it. Cells
  it stands over at one level, joined by their sides, are a lake where there are more than
  `MIN_LAKE_CELLS` (4, a guess and a knob) of them and at least `MIN_RIVER_FLOW_M3_PER_S`
  (1 m³/s) would leave it full: the rain on it and all that runs into it. A hollow fed less
  stays dry and drains as the flood found it.
  - The lake drains by one cell, the first of its cells the flood reached. Any other of its
    cells that drained out of it is made to drain to that one, so one river leaves a lake.
  - Its water stands as high as its rim.
  - Its outline follows the ground's contour at the water's height round the outside of its
    cells: a point on each side between a cell of the lake and one beyond, where the ground,
    taken as straight between the two cells' middles, stands at that height. Where the cell
    beyond stands lower or is another lake's, the point is on the side between them. Ground
    inside it that stands over the water is an island.
  - A river that reaches it ends at the middle of the first of its cells, with its bed no
    higher than the water.
  - A reach begins at the middle of its last cell with its bed at the water's height and runs
    on over the rim, so every river runs on through its lakes to the sea.
  - Its water is not on the ground's columns, which are as they would be without it.
  - The rain on it and on what drains to it all runs on: nothing is taken for evaporation.
- A smaller hollow has no lake and is crossed as before, by a gorge.
- `drains_to`, on the routing's grid: a lake's cell says the lake, a river's cell its reach,
  any other land cell what the cell it drains to says, and the sea and land draining
  straight to it say the sea. No cell is a sink or not known.
- A cell's flow is the rain on it and on every cell draining through it: the year's mean rain
  × the cell's area × `RUNOFF_FRACTION` (0.5, a guess).
- A cell is on a river where its flow is `MIN_RIVER_FLOW_M3_PER_S` (1.0) or more. The knob
  sets how many rivers there are.
- A bed starts at the cell's solid elevation and is cut down to the lowest bed upstream of it,
  so a river leaving a hollow runs through its rim in a gorge.
- A reach begins at a river's head, at each confluence and where a river leaves a lake, and
  has a point at each cell's middle. A river's last point is the sea cell it reaches, its bed
  at 0.
- Across ground the flood levelled, a river runs straight along the grid's rows, columns and
  diagonals.

**The landforms** (`landforms(seed, radius_m, ground_grid)`), found on a grid of
`LANDFORM_CELLS_PER_SIDE` (2,048) cells a face or the ground's if narrower, at the ground
grid's own heights (`solid_elevation_m` on the ground's grid at the landform grid's cell
middles), written with the water's index grid, kinds `cliff`, `ridge`, `valley floor`.

**The cliffs** (`cliffs.rs`):

- A cell's side is a piece of cliff where the ground drops across it more steeply than
  `CLIFF_SLOPE_DEG` (30°) between the two cells' middles. Measured with `relief_summary
  --across-cells 8` (256 m) on the default planet: 1 % of ground over 2,000 m is steeper
  than 28 to 31°.
- A point is the middle of its side, its top the higher cell's height, its foot the lower's.
  A side is walked with its higher cell on the left, so the foot is on the right.
- Pieces join where one begins at the corner the last ends at, or failing that at another
  corner of a cell meeting there: a cliff slantwise to the grid steps across it.
- Lines of fewer than `MIN_CLIFF_SIDES` (4, a guess) are dropped.
- Measured on the default planet (2026-12-21): 10,399 pieces of cliff join into 5,558 lines,
  most of one piece. 638 lines of 4 or more remain: 3,494 points, 836 km, none closed, the
  longest 16 points. The median drop is 157 m, 99 % under 217 m, the most 270 m.

**The ridges and valley floors** (`ridges.rs`), a valley floor found as a ridge of the ground
turned upside down:

- The heights are smoothed twice, each cell the mean of the square of cells
  `RIDGE_HALF_WIDTH_M` (1,000 m, Mason's choice) either side, 4 cells at the default radius.
  Once lets ripples finer than the square through and they break the crests: the longest
  ridge ran 127 cells smoothed once, 353 twice (measured, no threshold).
- A cell is on a crest where, of the two ways across it (its row, its column), the one it
  stands sharpest over the smoothed ground the half width out either side, it is higher than
  both cells beside it and at least `MIN_RIDGE_SHARPNESS_M` (20 m, a guess; nothing in the
  noise breaks there) over the mean of that ground. Not the diagonals: across one a
  plateau's corners stand over both neighbours.
- Crest cells touching across a side, or across a corner where neither cell across the sides
  between them is a crest cell, are walked into lines from their ends; a fork begins a line
  down each branch, and what is left is rings, closed.
- A point is a cell's middle. A ridge's top is the smoothed crest and its foot the mean of the
  smoothed ground the half width either side; a valley floor's the other way up.
- Lines shorter than the ridge's width (2 × the half width + 1 cells, 9) are dropped.
- Measured on the default planet (2026-12-21): 5,572 ridges, 110,545 points, 27,498 km, none
  closed, median 3.9 km, 99 % under 16.7 km, the longest 31.6 km; top over foot median
  33.9 m, 99 % under 84.7 m. 5,066 valley floors, alike. All three kinds found in 2.1 s.

**The summits and passes** (`point_landforms(&Landforms, radius_m)`, `summits.rs`), found on
the ridge lines and written with the water's index grid, kinds `summit`, `pass`:

- A summit is a ridge point higher than every other ridge point within `SUMMIT_RADIUS_M`
  (5,000 m, a guess), on its line or another; of two at one height the first met. A fork's
  point, in each line from the fork, is one point.
- A pass is the lowest point of a ridge line between two summits one after another along it,
  where it dips at least `MIN_PASS_DEPTH_M` (50 m, a guess) under the lower. A ridge is cut
  into lines at its forks, so no pass is found between summits on two branches.
- Each stands at its ridge point's top, the smoothed ground's.
- Measured on the default planet (2026-12-21): 2,247 summits, median 2,150 m; 23 passes.
  Of 5,572 ridge lines, 3,293 hold no summit, 2,253 one and 26 two or more, and 23 of those
  26 pairs of summits dip 50 m or more between: the summits' radius against lines of median
  3.9 km, not the dip, is what keeps passes few. Found in 0.1 s.

**The climate**, each step reading only those before it. Distances in the belts and the rain
are Earth's whatever the planet's radius, so a small planet keeps Earth's belts.

| Step | From | How |
|---|---|---|
| sunlight | tilt | the day's mean at the top of the air for a latitude and day, a circular orbit, a star of 1,361 W/m² |
| temperature at sea level | sunlight, year length | Budyko's energy balance of each place alone, solved exactly for its settled year: `C dT/dt = a S − (A + B T) − γ (T − planet mean)`, with North, Cahalan and Coakley 1981's `A` 203.3 W/m², `B` 2.09 W/m²/°C, `γ = 6 D` 3.894 W/m²/°C, `a = 0.681 − 0.202 P2(sin latitude)`, `C` 0.16 `B` years over land and 4.7 `B` years over sea |
| sea about a cell | ground | the cells' sea spread 5° wide; a cell's year is the land's and the sea's mixed by it |
| temperature at the ground | height | 6.5 °C colder a kilometre up |
| tropical cell's width | day length | the root of Held and Hou 1980's equation 17 for `R = g H Δ_H / (Ω a)²`, with its standard case's `H` 8 km and `Δ_H` 1/3, Earth's `g` and `a`: 24.1° for Earth (worked out), 12.7° for a 12 hour day, 86.1° for a day of 40 |
| belts | warmest latitude of each part | a rain belt following the warmest latitude up to half the cell's width; the cell's edge that width from it; a polar front halfway from there to the pole; trades, westerlies, polar easterlies |
| rain | winds, temperature, sea | water carried down the wind on the climate grid for 60 days in steps of 6 hours: taken up over sea, rained faster where air rises, all of what the air cannot hold at the ground's temperature rained at once |
| biome and root depth | the Köppen class of a cell's year | a table by class; root depths are Schenk and Jackson 2002's D95 by vegetation type |

- Guesses, each a named constant: 3 days for sea to fill the air, 10 days for full still air
  to rain out, 4 times as fast where air rises most, half of land's rain returned to the air,
  the winds' speeds, the 5° of sea about a cell, the polar front's place and strength, the
  rain belt's reach, 2 km for the height water vapour thins over.
- The table from class to biome is this crate's own. `mangroves` and `flooded grasslands and
  savannas` are never written. `ET` ground whose year at sea level is not polar is `montane
  grasslands and shrublands`.
- Not modelled: more than one tropical cell a side, ocean currents, ice turning sunlight away.

| Köppen class | Biome | Root depth, m |
|---|---|---|
| `Af`, `Am` | tropical and subtropical moist broadleaf forests | 0.91 |
| `Aw` | tropical and subtropical grasslands, savannas and shrublands | 0.94 |
| `BWh`, `BWk` | deserts and xeric shrublands | 1.12 |
| `BSh` | tropical and subtropical grasslands, savannas and shrublands | 1.44 |
| `BSk` | temperate grasslands, savannas and shrublands | 1.20 |
| `Csa`, `Csb`, `Csc` | mediterranean forests, woodlands and scrub | 1.71 |
| `Cwa` | tropical and subtropical dry broadleaf forests | 0.95 |
| `Cwb` | tropical and subtropical coniferous forests | 1.21 |
| `Cwc`, and `ET` by height alone | montane grasslands and shrublands | 0.40 |
| `Cfa` | temperate broadleaf and mixed forests | 1.21 |
| `Cfb`, `Dwa`, `Dwb`, `Dfa`, `Dfb` | temperate broadleaf and mixed forests | 1.04 |
| `Cfc`, `Dsa`, `Dsb` | temperate conifer forests | 1.04 |
| `Dsc`, `Dsd`, `Dwc`, `Dwd`, `Dfc`, `Dfd` | boreal forests or taiga | 0.58 |
| `ET` | tundra | 0.29 |
| `EF` | rock and ice | 0.00 |

**The columns.** Recorded traits: `stony`, `carbon` and `rust`.

From the top down a column is a soil, on land where the wear leaves any, then what the wear
left of its province's beds, then the province's basement, of thickness not known. A bed
worn away whole is left out. A cell whose ground is under 0 is marked sea (`is_under_sea`).
No column carries ice yet.

| Stratum | Material | Form | Thickness | Age | Setting | Event | Strain | Bed |
|---|---|---|---|---|---|---|---|---|
| soil | that of the rock under it | by that rock, `sand` under a desert | by the wear, to 1.15 m | its thickness over the wearing rate | `land` | `nothing` | 0 | none |
| rock older than 150 My | the province's | `solid` | the bed's less what is worn off it | the bed's | the bed's | the older strain's, 150.0 My | the older strain | the bed's |
| rock of 150 My or younger | the province's | `solid` | the bed's less what is worn off it | the bed's | the bed's | `nothing` | 0 | the bed's |

A bed's number is its province's, from 1 in the table's order, times 65,536, plus the bed's
place in the province from 1 at the top before any wear. The basement is the bed after the
last.

**The provinces.** Six, each a list written in `test_planet/province.rs`, from no history. A
place lies in the province whose own noise is the highest there (fractal noise of 4 layers,
2 lattice points across the radius), so provinces are about half a radius wide. Beds from the
top down as material, metres, My, setting.

| Province | Beds | Basement |
|---|---|---|
| platform | `sandstone` 800, 120, `shelf`. `limestone` 400, 200, `shallow sea` | `granite`, 2,500, `craton` |
| lava plain | `basalt` 700, 60, `rift`. `tuff` 150, 65, `rift`. `conglomerate` 300, 230, `rift` | `gneiss`, 1,900, `craton` |
| fold belt | `slate` 500, 380, `deep sea`. `quartzite` 200, 420, `shelf`. `schist` 900, 450, `wedge` | `migmatite`, 1,100, `craton` |
| volcanic arc | `andesite` 600, 20, `arc`. `dacite` 250, 35, `arc`. `greywacke` 700, 170, `wedge` | `granodiorite`, 250, `arc` |
| basin | `shale` 600, 90, `shallow sea`. `coal` 30, 300, `land`. `siltstone` 350, 305, `land`. `dolostone` 450, 350, `shallow sea` | `tonalite`, 2,700, `craton` |
| ocean floor | `chert` 120, 160, `deep sea`. `basalt` 900, 170, `ridge`. `gabbro` 1,500, 172, `ridge` | `peridotite`, 175, `ridge` |

**The soil.** Its depth is the one at which rock turns to soil as fast as the ground wears.
Heimsath, Furbish and Dietrich 2005 (Geology 33 (12), 949–952), equation 2, fitted at Point
Reyes, California, on granitic rock under a Mediterranean climate: soil is made at
`(88 ± 6) e^(−(0.017 ± 0.001) H)` m/My under soil `H` cm deep. So `H = ln(88 / E) / 0.017`
for ground wearing at `E` m/My.

| Of the soil | From | How |
|---|---|---|
| thickness | the wearing rate | the depth above, rounded to 0.01 m. No soil where it rounds to 0, which is ground wearing at 88 m/My or faster: the rock is bare. No deeper than 1.15 m, the deepest the paper finds on its ridges |
| age | thickness, wearing rate | how long the wear takes to carry the thickness off, to 2 figures |
| form | the rock under it | `loamy sand` on `sandstone`, `quartzite` and `chert`. Else by the rock's family: `sandy loam` on plutonic, `silty clay loam` on volcanic, `clay loam` on chemical or organic, `silt loam` on clastic, `loam` on metamorphic. Under `deserts and xeric shrublands` it is loose `sand` |
| `stony` | the wearing rate | 3 × `E / 88`, rounded |
| `carbon`, `rust` | the biome | the table below |

| Biome | `carbon` | `rust` |
|---|---|---|
| boreal forests or taiga, tundra, flooded grasslands and savannas, mangroves | 3 | 0 |
| temperate conifer forests, temperate broadleaf and mixed forests, temperate grasslands, montane grasslands | 2 | 0 |
| tropical and subtropical moist broadleaf forests | 2 | 3 |
| tropical and subtropical dry broadleaf forests, coniferous forests, grasslands | 1 | 2 |
| mediterranean forests, woodlands and scrub | 1 | 1 |
| deserts and xeric shrublands | 0 | 1 |
| rock and ice | no soil | |

- The forms by rock, the stoniness and the table by biome are this crate's own, from no paper.
- The paper finds bare tors wearing slower than rock under thin soil. Not modelled: bare
  rock here wears as its slope says.
- The fit is one site's. It is used under every climate.
- Not modelled: sediment on the sea floor, scree on bare rock, soil carried downhill.

Each value is worked out from the noise in one direction alone, its slope and curvature
included, and nothing is run forward in time. Lengths are the planet's own, by its radius.

| Value | From | How |
|---|---|---|
| `erosion_rate_m_per_my` | the ground's slope and its height | the faster of two laws of Montgomery and Brandon 2002. By slope, equation 1, `E = E0 + K S / (1 − (S / Sc)²)` with `E0` 0.016 mm/yr, the least it reports, its Figure 1's `K` 0.6 mm/yr and `Sc` 40°, `S` the slope's tangent; slopes over 33°, the steepest the figure's points reach, wear as 33°. By height, equation 2, `E = E0 + K R / (1 − (R / Rc)²)` with `E0` 0.01 mm/yr, `K` 0.00025 mm/yr a metre, `Rc` 1,500 m, the relief `R` taken as `VALLEY_DEPTH_FRACTION`, 0.2, of the height over 0 and no more than 0.9 `Rc`. 0 under the sea. Rounded to 1 m/My |
| `eroded_thickness_m` | the ground's height and its rock's unworn top | how far the ground stands under the unworn top, and 0 where it stands over it. Under the sea too. Rounded to 1 m, as a cell's height is. Taken off the top of the beds |
| bend | each noise layer's curvature | a thin elastic plate, flat, 25 km thick (a guess), `E` 70 GPa, `ν` 0.25, crust 2,700 and mantle 3,300 kg/m³ (remembered): a layer of wavelength `λ`, two of its lattice steps, sags the plate by `1 / (1 + D k⁴ / (Δρ g))` of a floating column's sinking. The sharper curvature first, its direction the axis. Rounded to 2 figures |
| the older strain | the first 2 noise layers, the broad ground | `ln(1 + H ρm / (ρm − ρc) / 35 km)` for broad ground `H` over 0. Over 0: shortened up the broad slope, the axis, `folded`. Under 0: stretched up the slope, stored as the amount across an axis lying across the slope, `stretched`. Rounded to 0.01, and `nothing` with no event age where that is 0 |

- **The unworn top** (`relief::unworn_elevation_m`) is where the top of the rock stood before
  any wear: the broad ground, 5 layers of noise, with every finer layer at its highest, the
  layers no grid carries with them.
  - The finer layers together reach 226 m at most (worked out: the sixth layer's 113 m and
    each after it half the one before), times the detail's strength, 6, times the roughness
    of the broad ground there. That is 68 m over the broad ground at the sea and 1,355 m
    over it from 3,000 m up.
  - It is the same for a seed on every grid, and no grid's ground stands over it by more
    than the rounding of a height to a whole metre.
  - So a bed's bottom stands at one height on every grid and under neighbouring cells, to
    within half a metre, whatever the ground over it does, and a valley cut by the finer
    layers lays bare the bed under its rim's. The soil lies on top of that, so a bed's surfaces under a column
    with soil stand the soil's depth lower, 1.15 m at most.
  - A grid too coarse to carry a finer layer has every column worn by the mean, since its
    ground is the broad ground alone.
  - The worn thickness is not the rate over a length of time. The rate is the present's.
- Each number of an axis is rounded to 1/64, so an axis is of length one to within that.
- The second derivatives of the noise jump across its lattice planes, and the bend with them.
- The noise has no valleys, so its slopes are lower than the paper's, which are means of a
  10 m map's slopes over 10 km.
- `VALLEY_DEPTH_FRACTION` is a knob, not a finding: high ground is taken to be cut by valleys
  that fraction of its height deep, so that mountains wear bare and lowlands keep soil. At
  0.2 level ground is bare from about 1,500 m up, at 0.3 from 1,000 m, at 0.1 from 3,000 m
  (worked out).
- Not modelled: the planet's roundness and the sea's weight in the bend, and anything that
  holds a small planet's ground up but a root in the strain.

## Examples

**`test_planet`** writes the test planet and prints its size, write time, each section's bytes
and the ground's bytes by surface and band.

`cargo run --release -p wildeplanet-format --example test_planet -- --name test --seed 1 --radius-m 166886 --cells 128 --out .tmp/planets`

| Flag | Default |
|---|---|
| `--name <name>`, the planet's and the file's | `test` |
| `--seed <n>` | 1 |
| `--radius-km <km>` | |
| `--radius-m <m>` | 333,772, a face 2^19 m across |
| `--cells <n>`, cells a face side | 16,384, a cell 32 m across at the default radius |
| `--out <dir>` | `.tmp/planets` |
| `--tilt-deg <degrees>` | 23.44 |
| `--day-hours <hours>` | 24 |
| `--year-days <days of 24 hours>` | 365.25 |

**`relief_summary`** prints the test planet's heights and the slope between cells a few apart
by band of height, worked out from `solid_elevation_m` with no file, at a spread of places on
every face. `--seed <n>` (1), `--radius-m <m>` (333772), `--cells <n>` (16384), `--places <n>`
along each face side (256), `--across-cells <n>` between a slope's ends (1).

**`landform_summary`** prints the test planet's landforms, `test_planet::landforms`, with no
file, kind by kind: how many lines and points, how many closed, and by share the top over the
foot, the line length and the points a line; then the summits and passes,
`test_planet::point_landforms`, by share their elevation, and how many ridge lines hold no
summit, one and two or more. `--seed <n>` (1), `--radius-m <m>` (333772),
`--cells <n>` (16384).

**`directions_timing`** times a tile's directions, `directions_at` over the tile and
`direction_at` point by point, and prints each one's median nanoseconds a tile. Run it with
`--release --config profile.release.lto=false` to time it as a crate with no LTO calls it.
`--cells <n>` (16384), `--tile-side <n>` (68), `--tiles-per-round <n>` (600), `--rounds <n>`
(21). Measured on 17 December 2026 at the defaults: `directions_at` 9,460 ns a tile,
`direction_at` 63,500 ns.

**`test_planet_passes`** times what writing the test planet is made of, each into nothing:
every cell's elevation alone, a field of one value, that field with the elevations worked out
and thrown away, the climate under Earth's orbit, the biome field, the root depth field and the
whole file. `--seed <n>` (1), `--radius-m <m>` (166886), `--cells <n>` (8192).

**`climate_summary <planet.wp>`** prints a planet's climate for reading by eye: its orbit, the
land's share and mean height of a ground up to 1,024 cells a face, the mean temperature and rain
of the planet and of each 15° of latitude, the share of the climate grid in each Köppen group,
the land's share in each biome with its mean root depth, and its rivers: reaches, points,
mouths, length in all, the greatest flow, how far the beds lie under the ground, and its
lakes: how many, how many a river leaves, the reaches flowing into them, the most corners an
outline has and the highest.

**`column_summary <planet.wp>`** prints what a planet's columns say for reading by eye: the
land's share, the least, mean and most of the land's wearing rate and thickness worn off, the
land's share by top rock and by the form at its top, the depth of its soil and loose ground
and how much of that is rusted or richest in carbon, the plate's sharper bend, the deepest rock's strain, and the columns'
share by the deepest rock's event. It holds the whole ground.

**`water_summary <planet.wp>`** prints what reading a planet's water by place costs: the
section's bytes, the time to open its index, how many tiles list a reach and how many
listings there are, the bodies with their corners, the time to read them all and their
listings, the time to read the curves near the busiest tile, and the time to read the whole.

**`block_sizes`** rewrites a planet in memory with each block side and prints, for each, the bytes
of its surfaces and two bands, the file's bytes, and the time to read a block to the surface, the
first band and full depth.

`block_sizes <planet.wp> [--first-band-depth-m <m>] [--sides <n,n,...>]`

| Flag | Default |
|---|---|
| `--first-band-depth-m <m>` | `DEFAULT_FIRST_BAND_DEPTH_M` |
| `--sides <n,n,...>` | each power of two from 8 up to the face's side or `MAX_BLOCK_SIDE`, whichever is less, that divides the face's side |

## Measurements

### Block side

Measured 2026-12-12 on 32 threads with `block_sizes`, on the test planet at 1,024 cells a face
(6,291,456 cells), bands cut at 100 m. File is the whole file; read is one block read and decoded
to full depth.

| Side | File, bytes | Read a block, ms |
|---|---|---|
| 16 | 20,667,800 | 0.038 |
| 32 | 17,024,371 | 0.123 |
| 64 | 15,830,289 | 0.459 |
| 128 | 15,550,153 | 1.80 |
| 256 | 15,168,968 | 7.39 |
| 1,024 | 15,519,837 | 193 |

### Test planet files

Measured 2026-12-15 on 32 threads with `test_planet`, seed 1, radius 166,886 m, Earth's orbit,
default layout.

| Cells a face | File, bytes | Written in, s | Surface, bytes | Band 0, bytes | Band 1, bytes | `temperature`, bytes | `rain`, bytes | `biome`, bytes | `root_depth`, bytes | `water`, bytes |
|---|---|---|---|---|---|---|---|---|---|---|
| 128 | 4,109,445 | 0.2 | 165,283 | 1,367,271 | 567,328 | 962,531 | 979,658 | 8,165 | 9,841 | 46,965 |
| 1,024 | 45,424,550 | 1.8 | 8,113,192 | 26,522,593 | 8,421,951 | 962,531 | 979,658 | 110,697 | 138,960 | 148,382 |
| 8,192 | 723,064,989 | 92.6 | 118,396,275 | 429,869,298 | 165,544,409 | 962,531 | 979,658 | 2,715,498 | 3,451,074 | 148,382 |

- Since `air` and `gas` joined the names a file lists, every file is 8 bytes longer than the
  table says (measured at 128 a face: 4,109,450 bytes under a name 3 letters shorter).
- The section was named `watercourses` when these were measured. Named `water`, the file at
  1,024 is 7 bytes shorter, 45,447,782 (measured).
- With lakes and `drains_to` (measured 2026-12-15 at 1,024 a face, timings one run each):
  the file is 45,646,412 bytes written in 1.7 s, `water` 296,872 bytes and `drains_to`
  72,635.
  - 276 lakes, 130 with a river leaving and 114 reaches flowing into them, their outlines
    12,634 corners in all and 458 at the most, the highest at 3,491 m.
  - 376 reaches of 6,930 points to 183 mouths, 3,938 km in all: 1,188 km less river than
    without lakes, that much now lying under them. One mouth fewer: a lake's cells that
    drained out by another way than its first now drain by its first.
  - Beds lie 3 m under the ground on average and 31 m at the deepest, where they were 20 m
    and 566 m: the deep gorges were the ways out of hollows that are now lakes.
- With outlines along the contour (measured the same day): the file is 45,642,227 bytes and
  `water` 292,691, inflating to 1,159,808, 8,908 bytes less: 742 fewer points of 12 bytes,
  where two sides running one after the other shared a point at the middle of a cell standing
  just at the water's height.
- With only fed lakes (measured the same day): 130 lakes, every one with a river leaving, 114
  reaches flowing into them, the highest at 2,538 m where it was 3,491. The 146 hollows that
  less than 1 m³/s would leave are dry. 375 reaches of 6,924 points to 182 mouths, 3,935 km.
  The file is 45,575,064 bytes, `water` 235,877 and `drains_to` 62,380.
  - `water` inflates to 1,168,716 bytes (worked out and matching: 143,112 of reaches,
    154,920 of bodies, 786,440 of the index's two lists of starts, 84,244 of its 11,086
    reach listings and 9,975 body listings).
  - `drains_to` inflates to 6,291,456 bytes, 4 for each of the routing grid's 1,572,864
    cells.
  - The index opens in 1.0 ms, every body is read in 5.5 ms, and the whole is read and
    checked in 19 ms, where it was 0.7 ms without bodies: each outline's sides are set
    against each other.
- Before the test planet had lakes, with bodies of standing water in the section, the
  section at 1,024 is 172,877 bytes and inflates to 1,022,028, and the file is 45,449,089
  (measured). The 393,220 bytes more inflated are the index's starts for the bodies, all 0,
  which deflate to 1,304. The file grew 3 bytes more than the section: the description is 8
  bytes longer and the directory it lies in is deflated. The index then opens in 1.2 ms,
  having twice the starts to inflate (measured, one run).
- Since the watercourses are in pieces with an index (measured 2026-12-15), the section is
  72,952 bytes at 128 a face and 171,573 at 1,024 and 8,192, and the files 4,135,474,
  45,447,789 and 723,088,233 bytes. At 1,024 the section inflates to 628,808 bytes (worked
  out and matching: 182,428 of reaches in 3 pieces, 393,220 of the index's starts for 98,304
  tiles, 53,160 of its 13,290 listings). 10,159 tiles list a reach, the busiest 9.
- Read with `water_summary` at 1,024 a face (measured, one run each): the index
  opened in 0.8 ms, the curves of the busiest tile's 9 reaches read in 0.3 ms, the whole
  read in 0.6 ms. The test planet's reaches fill 3 pieces, so reading by place saves little
  on it. At 8,192 the index opens in 6.8 ms, the file's directory being longer.
- The rivers are the same bytes at 1,024 and 8,192 a face, both being routed at 512. At 1,024
  they are 369 reaches of 8,900 points to 184 mouths, 5,126 km in all, the greatest carrying
  50.0 m³/s, their beds 20 m under the ground on average and 566 m at the deepest gorge.
  Without them the file at 8,192 was 722,916,585 bytes written in 86.9 s.

- Before the columns held wear, bend and strain, band 0 was 172,441 bytes at 128 a face and
  149,673,362 at 8,192, band 1 13,080 and 53,575,680, and the file at 8,192 was 330,214,125
  bytes written in 25.1 s. The values add 13.5 bytes a column at 128 a face, 0.76 at 8,192
  (worked out), since nearer neighbours round to the same numbers more often.
- With one soil the same on all land and wear by slope alone the file at 8,192 was
  638,719,401 bytes written in 40.5 s. Soil by wear and biome, and wear by height too, make
  it 2 % more and 4.7 s slower, the biome being worked out once more for each cell of the
  ground.
- With one province the file at 8,192 was 651,142,784 bytes written in 45.2 s. Six provinces
  make it 11 % more and 41.7 s slower: each cell reads six province noises of 4 layers, 24
  more readings of the noise.
- The climate is on 128 cells a face under every ground, so its two fields are the same
  bytes. Each is 2,359,296 bytes before deflation and packs to 41 % of that: at 128 a face
  the climate is 55 % of the file (worked out).
- At 8,192 a face a block of `biome` averages 28 bytes and one of `root_depth` 35 (worked out,
  over 98,304 blocks).
- The biome and the root depth are each a pass of their own over the noise and the climate.
  The passes are timed apart below.

**The columns of that planet**, read with `column_summary` from the file at 1,024 cells a
face, measured 2026-12-14. 48.8 % of its columns are land.

| | Least | Mean | Most |
|---|---|---|---|
| land wearing now, m/My | 16 | 71 | 250 |
| land worn off, m | 240 | 1,068 | 3,750 |
| soil and loose ground on land, m deep | 0.01 | 0.27 | 1.00 |
| the plate's sharper bend, 1/m | −5.1e-7 | 5.4e-9 | 5.4e-7 |
| the deepest rock's strain | −0.68 | −0.019 | 0.43 |

- 22 rocks lie at the top of the land. The most is `schist` on 20.9 % of it, then `basalt`
  and `dolostone` on 8.1 % each. `peridotite` shows on under 0.05 % and `chert` on none: its
  120 m are worn off all land, which has lost 240 m at least.
- 250 m/My is the highest ground's, 3,660 m: valleys of 732 m (worked out from the law).
- 23.0 % of the land is bare rock, wearing at 88 m/My or faster. The rest has loose `sand`
  at its top on 24.9 % of the land, `loam` on 12.8 %, `silt loam` on 11.1 %, `clay loam` on
  10.5 %, `silty clay loam` on 8.0 %, `loamy sand` on 6.3 % and `sandy loam` on 3.4 %. The
  deepest soil, 1.00 m, is level ground's by the sea, wearing at 16 m/My (worked out:
  `ln(88 / 16) / 0.017` is 100 cm).
- 67.5 % of the soil and loose ground is rusted and 8.8 % is richest in carbon.
- The widest layer, 167 km in wavelength, sags the plate by 2.9 % of a floating column's
  sinking, so the bend is that of a sag of about 340 m (worked out), where a plate 25 km
  thick sags by half at 400 km.
- The deepest rock is `folded` under 48.5 % of columns, `stretched` under 49.5 % and
  `nothing` under 2.0 %. The strain cannot pass −0.94 and 0.48, the broad ground's 3,871 m
  either way (worked out).

**Since the worn thickness is the gap under the unworn top** (measured 2026-12-22 on a test
planet of 1,024 cells a face and a radius of 166,886 m, 48.8 % land). The table's row of land
worn off and the first point under it are the older rule's, the rate over 15 My.

- Land has lost 13 m at least, 569 m on average and 2,436 m at most. The most a column can
  lose is twice 1,355 m (worked out), and none loses nothing since the finer layers are never
  all at their highest.
- 24 rocks lie at the top of the land. The most is `slate` on 16.1 % of it, then `basalt` on
  15.2 %, `shale` on 12.4 % and `sandstone` on 12.3 %. `chert` shows on 1.2 %: lowland keeps
  its top bed now.
- The file is 64,558,985 bytes where the same planet written at 0.6.0 is 47,010,134. Band 0
  is 39,006,369 bytes where it was 24,089,750, and band 1 10,371,921 where it was 7,740,255.
  - A column's worn thickness and its top bed's thickness now differ from its neighbours',
    which deflate worse than the old rule's steps of 15 m.
  - Less is worn off on average, so more beds are left: band 0 inflates to 538 MB where it
    was 489 MB, with the 4 bytes of each stratum's bed, and band 1 to 650 MB where it was
    440 MB.
  - With the worn thickness stored to 0.01 m the file is 84,636,743 bytes.

**The climate of that planet**, read with `climate_summary` from the file at 512 cells a face,
measured 2026-12-14. The ground is 49.3 % land standing 935 m on average.

| | Earth's orbit | No tilt | Tilt 45°, day 12 h |
|---|---|---|---|
| mean temperature at the ground, °C | 13.7 | 14.7 | 11.6 |
| mean rain, mm/day | 1.75 | 1.96 | 1.36 |
| 45° to 60° north, coldest and warmest part, °C | −7.1, 11.9 | 1.9, 1.9 | −10.6, 23.2 |
| 0° to 15° north, rain, mm/day | 3.35 | 4.27 | 1.86 |
| 15° to 30° north, rain, mm/day | 1.21 | 0.68 | 0.97 |
| land that is desert, % | 27.7 | 35.0 | 34.9 |
| land that is rock and ice, % | 0.4 | 17.9 | 0.0 |

- The mean at sea level under Earth's orbit is 16.7 °C (worked out: a quarter of 1,361 W/m²
  × 0.700 absorbed, less 203.3, over 2.09), and the land's height takes 3.0 °C off it over
  the planet (worked out: 49.3 % × 935 m × 6.5 °C a kilometre).
- The rain is all water the sea gave up, so 1.75 mm/day over the planet is 3.5 mm/day off
  each part of its sea (worked out). Earth's 2.7 mm/day falls on a planet 71 % sea (both
  remembered, read in no source).
- The two planets beside Earth's are at 256 cells a face, which the climate grid does not see.

### Test planet passes

Measured 2026-12-14 on 32 threads with `test_planet_passes` at 8,192 cells a face, one run,
nothing written to disk.

| Pass | Seconds |
|---|---|
| every cell's elevation, the work shared out once among the threads | 2.92 |
| a field of one value | 0.23 |
| a field of one value, the elevations worked out and thrown away | 3.27 |
| the climate | 0.13 |
| the biome field | 5.99 |
| the root depth field | 6.23 |
| the whole file | 26.27 |

- Reading a cell's climate and classing it adds 2.7 to 3.0 s to a field's pass over the
  elevations alone (worked out), where 2 to 4 s was guessed.
- The climate itself, on its own grid, is 0.13 s.
- The writer's batches add 0.1 s to the elevations in this run (3.27 against 2.92 + 0.23),
  where the runs under load below had 0.9 s.

Before the climate, measured 2026-12-13 with the biome and the root depth read off the land's
height, three runs. The machine carried other work, a load of about 5.

| Pass | Seconds, least to most |
|---|---|
| every cell's elevation, the work shared out once among the threads | 3.20 to 3.27 |
| a field of one value | 0.30 to 0.32 |
| a field of one value, the elevations worked out and thrown away | 4.38 (one run) |
| the biome field | 4.06 to 4.73 |
| the root depth field | 4.52 to 5.04 |
| the whole file | 22.84 to 27.99 |

- The elevations are 3.2 s of a field pass of 4.1 to 5.0 s.
- The writer's batches add about 0.9 s to the elevations: 4.38 s against 3.22 + 0.30 in the
  same run, with the values deflated the same in both.
- Deflating a field's true values costs nothing that shows: the biome field took no longer
  than the field of one value with the elevations worked out.
- The ground's pass is what is left of the whole file, 14.3 to 18.2 s (worked out).
- The whole file into nothing took as long as the 24.8 s it then took to disk, so the disk is not
  what the time goes to. Why it varies by 5 s between runs was not found; the machine's other
  work is a guess.
- Before the fields, the ground alone at 16,384 a face: 973,806,157 bytes in 50.4 s, surface
  286,622,707, band 0 471,469,201, band 1 214,302,720. Not measured again with the fields.
