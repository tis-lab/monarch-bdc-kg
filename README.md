# monarch-bdc-kg

The BDC knowledge graph: a released [monarch-kg](https://github.com/monarch-initiative/monarch-ingest)
as the base layer, with BDC-specific content appended on top, plus a coverage
dashboard tracking how well the graph meets the
[BDC KG Requirements & Gap Analysis](coverage-goals.yaml) rubric.

**[View the coverage dashboard →](https://tis-lab.github.io/monarch-bdc-kg/)**

Inputs are read from Google Cloud Storage and the built KG is published back
to `gs://monarch-bdc-kg/` — there is no GitHub release.

## Architecture

```
gs://data-public-monarchinitiative/monarch-kg-dev/latest/monarch-kg.duckdb   (base)
gs://monarch-bdc-kg/<ingest>/<YYYY-MM-DD>/*.{tsv,jsonl}                       (overlays, KGX)
        │
        ▼
conform (scalar coercion, base-wins node dedup, provided_by stamping)
        ▼
koza append  →  output/bdc-kg.duckdb
        ▼
verify (integrity gates) → coverage (goals vs actuals) → export (KGX TSV)
        ▼
gs://monarch-bdc-kg/kg/{YYYY-MM-DD}/ + kg/latest/
```

The conform step exists because `koza append` doesn't yet handle list→scalar
coercion, node collision policy, or provenance stamping — tracked upstream as
a proposed `koza layer` verb. As koza grows those capabilities, conform shrinks.

## Layers

Declared in [`sources.yaml`](sources.yaml). Current:

| layer | edges | what |
|---|---|---|
| semmeddb | ~28k | Procedure→Disease/Phenotype (diagnoses/treats), LLM-verified SemMedDB, built by [semmeddb-procedure-ingest](https://github.com/monarch-initiative/semmeddb-procedure-ingest); ncit tier is open, snomedct tier is RESTRICTED (labels) — keep the built KG private unless sources are rebuilt with OUTPUT_TIER=open |
| snomed-hasfocus | ~900 | high-precision Procedure→Disease/Phenotype from SNOMED CT Has-focus (SNOMEDCT: codes only, labels blank per license) |

## Usage

```bash
just setup      # uv sync
just all        # download → conform → layer → verify → coverage
just export     # KGX TSV
just upload     # publish to gs://monarch-bdc-kg/kg/{date}/ + latest/
```

Requires `gcloud` auth with access to the Monarch GCS buckets.

## Variable library (exploratory)

`just varlib` loads the BDC variable library into a `varlib` schema in the same
duckdb, beside the KG tables. It never modifies the KG's own tables, so the KGX export,
verify and coverage are unaffected; a duckdb uploaded after `just varlib` does carry the
`varlib` schema (public metadata only, no participant data). The load runs in one
transaction. Inputs are pinned by commit in [`varlib.yaml`](varlib.yaml):

| input | from | gives |
|---|---|---|
| variable library | `dm-bip extract-variable-library` ([linkml/dm-bip#376](https://github.com/linkml/dm-bip/pull/376)) | per-phv `SingleContinuousVariable` / `SingleCategoricalVariable` entries of [bdc-variable-library](https://github.com/linkml/bdc-variable-library) |
| mapping provenance | `dm-bip extract-mapping-provenance` | which phvs each HV trans-spec reads |
| concepts | [tis-lab/BDC-VarLib](https://github.com/tis-lab/BDC-VarLib)'s `scripts/build_bdc_varlib.py`, run over the same pinned specs | one concept per code a BDCHM class uses (e.g. MONDO:0005044), named with the KG's label |
| SSSOM bridges | [monarch-mapping-commons#86](https://github.com/monarch-initiative/monarch-mapping-commons/pull/86) (OMOP → LOINC / SNOMED CT) | `varlib.bridge_mapping`: one hop for concept codes the KG doesn't carry |
| library variables | [linkml/bdc-variable-library](https://github.com/linkml/bdc-variable-library) schema, read with SchemaView | its Integrated / Compound variable classes as rows, with the unit, method and concept codes of the record each instantiates |

Tables are in [`sql/varlib_schema.sql`](sql/varlib_schema.sql), and views joining
them to each other and to the KG are in [`sql/varlib_views.sql`](sql/varlib_views.sql):

- `varlib.variable_concept`: phv → concept, as BDC-VarLib lists them or through mapping provenance (same spec file, BDCHM class and dataset)
- `varlib.concept_doc` and `varlib.variable_doc`: one search document per concept and per variable, with KG anchor labels and closure ancestors
- `varlib.library_variable_concept`: bdc-variable-library variables to concepts, by the concept code their record fixes (drug, condition and procedure codes only so far)
- `varlib.lexicon` and `varlib.lexicon_word`: every surface string and word with a weight, the input to a words-mode autocomplete

## Search API

[`search/`](search/) is `bdc-search`, a Rust service that answers Monarch v3 routes from a
[tantivy](https://github.com/quickwit-oss/tantivy) index of the KG's nodes. Because responses
match Monarch's, the BDC data portal middleware can point its `MONARCH_BASE_URL` at it.

`just search-index` exports the documents with `scripts/export_search.py`, which blanks the
labels of any restricted sources (search.yaml) once for both exports (see [docs/adr](docs/adr)); terms are defined in
[CONTEXT.md](CONTEXT.md).

When the duckdb has the `varlib` schema, `just search-index` also writes the harmonized
concepts (`sql/search_concept.sql`: one per concept code, labelled from the KG) beside the
index. The `/bdc` routes serve them in the middleware's own index format, so its
`HARMONIZED_INDEX` can point at `/bdc/harmonized-index.json` instead of its bundled file, and
`/search` and `/autocomplete` hits carry the same `bdc` coverage the middleware computes.

Ancestors are matched; descendants are returned:

The closure is monarch-kg's: `rdfs:subClassOf`, part of (`BFO:0000050`) and has phenotype
affecting (`UPHENO:0000001`), the three predicates monarch-ingest builds it over.

- **Concepts** carry `ancestors`, the terms they're under as `{id, label}`: the concept code,
  the KG nodes it is or maps to by exactMatch, and every term above those in the
  KG closure. They also carry `descendants`, the other harmonized concepts under them.
  `/bdc/concepts?ancestor=MONDO:0004995` returns every concept under cardiovascular disease.
  Text search matches ancestor labels too, after the middleware's own matches, so
  `q=cardiovascular` finds hypertension through its superclass "cardiovascular disorder".
- **KG entities** are indexed with their own id and every term above them in the KG closure, so
  `/v3/api/search?q=heart&ancestor=MONDO:0004995` searches within cardiovascular disease (also on
  `/autocomplete`), and `ancestor=UBERON:0000948` finds heart parts and heart phenotypes. Ancestors are indexed, not returned. Each hit's `bdc` block adds the
  harmonized concepts under it (`descendantConcepts`, `descendantStudyCount`,
  `descendantStudies`), so "lung disorder" shows the 4 concepts beneath it.

Closure is for matching; direct links are for drawing a tree:

- **Concepts** also carry `parents` and `children`: the nearest harmonized concepts above and
  below, with no other concept between (stroke's children are ischemic and hemorrhagic stroke;
  its 7 descendants go deeper). Concepts sharing an anchor are equivalents, not parent and child.
  `anchors` lists the KG nodes the concept is or maps to.
- **KG entities** answer `/v3/api/entity/{id}` with `parents` and every direct child, each
  `{id, label, predicate}` from the KG's `biolink:subclass_of` and `biolink:part_of` edges
  (hereditary disease has 1,894). Search and autocomplete hits leave them out.

Search hits and `/v3/api/entity/{id}` carry `bdchm_classes`, the BDC-HM classes a cohort
criterion on the term searches (`criterionType`, BDC-Portal#204), and `bdchm_class_basis`, the
rule that gave them (`search/src/term_class.rs`). The first rule with an answer decides:

1. **`concept`:** the term is a harmonized concept, used under these classes in the HV specs.
2. **`descendants`:** the classes of the harmonized concepts under it. Heart is Condition through
   angina and LVH; blood lipid amount is MeasurementObservation through HDL and LDL.
3. **`category`:** its Biolink category, where that names one class: Disease and
   PhenotypicFeature are Condition, Drug is DrugExposure, Procedure is Procedure, and
   ClinicalMeasurement is MeasurementObservation. Such a term has no concept under it, so a
   query on it finds only records coded below it that aren't concepts.

Other terms have no class: ChemicalEntity covers drugs and measured analytes alike, and anatomy
says nothing about the record. Two or more classes mean the client must ask which is meant; no
term in the 2026-12-10 KG has that today. bdc-dp-middleware's `scripts/build_term_closure.py`
applies the same rules for `catalog.term`.

`/bdc/words` completes single words rather than finding entities: the vocabulary
(`sql/search_words.sql`) is the words of KG labels plus, with the `varlib` schema, the words of
variable descriptions and value labels, ranked by BDC use first and KG use second.

| route | parameters |
|---|---|
| `GET /v3/api/autocomplete` | `q` (top 10), `ancestor` (repeatable: only entities at or under these terms) |
| `GET /v3/api/search` | `q` (default `*:*`), `category` (repeatable), `ancestor` (repeatable: only entities at or under these terms), `limit` (0-500, default 20), and either `offset` (offset + limit ≤ 10,000) or `cursor` (`*`, then each response's `next_cursor`, for any depth) |
| `GET /v3/api/entity/{id}` | node fields, plus direct `parents` and `children` and `bdchm_classes`; no associations |
| `GET /bdc/harmonized-index.json` | the harmonized concepts in bdc-dp-middleware's index format (schemaVersion 2) |
| `GET /bdc/concepts` | `q` (text, or a CURIE for an exact lookup), `ancestor` (repeatable: only concepts under these terms; `q` then optional), `limit` (default 25) |
| `GET /bdc/concepts/{curie}` | one harmonized concept |
| `GET /bdc/words` | `prefix` (its last word is completed), `limit` (0-100, default 10), `fuzzy` (also words one typo away) |
| `GET /docs`, `/openapi.json` | interactive docs and the OpenAPI description |
| `GET /health/live`, `/health/ready` | probes |

```bash
just search-index   # sql/search_entity.sql → data/search/entities.jsonl → data/search/index
just search-serve   # http://localhost:8080/v3/api/autocomplete?q=pulmonary%20hyper
just search-image   # linux/amd64 image; run with the index mounted at /index
```

The release artifact (`just search-release`, published as `kg/{release}/search/index.tar.gz`
with a `manifest.json`) is one `index/` directory, which is everything the server reads:

| file | contents |
|---|---|
| tantivy segments, `meta.json`, `bdc-search-index.json` | the KG entity index (`sql/search_entity.sql`) |
| `concept.parquet` | harmonized concepts (`sql/search_concept.sql`); its key/value metadata holds the HV `revision` and `generated` date |
| `term_closure.parquet` | one (ancestor, descendant) row per entry of each concept's `ancestors`, for the cohort builder's `catalog.term_closure` |
| `word.parquet` | the `/bdc/words` vocabulary (`sql/search_words.sql`) |
| `manifest.json` | the KG release, HV revision, bdc-search commit and counts, as `/version` reports them |

The Parquet tables can be queried directly, e.g. `duckdb -c "SELECT * FROM 'index/concept.parquet'"`.

The query mirrors monarch-app's autocomplete: Monarch's query fields and boosts, every
word required, and Monarch's category, deprecation and exact-synonym multipliers. Analyzers
follow monarch-ingest's Solr field types. The API is served with controlled access (the data
portal is behind BDC login), so licensed labels such as the SemMedDB snomedct tier's SNOMED CT
names are searchable. For a deployment without access control, list those sources under
`restricted_label_sources` in [`search.yaml`](search.yaml) and their labels and text are
blanked in both exports ([ADR 3](docs/adr/0003-blank-restricted-labels-at-export.md)).

Cursor pages report `offset: 0`: a cursor walk has no offset, so count pages client-side.

`/docs` is an interactive page for every route (Swagger UI over `/openapi.json`).

Set `BDC_SEARCH_API_KEY` and every route except the health probes and the docs requires the
key, sent as `X-API-Key: <key>` or `Authorization: Bearer <key>`; without it, the API is open.
On `/docs`, enter the key once under **Authorize**.

```sh
BDC_SEARCH_API_KEY=… just search-serve
curl -H "X-API-Key: $BDC_SEARCH_API_KEY" 'http://localhost:8080/v3/api/search?q=asthma'
```

## Coverage dashboard

Published at **<https://tis-lab.github.io/monarch-bdc-kg/>**.

`just coverage` writes `output/coverage.json` (full rubric matrix, judged
against the goals in `coverage-goals.yaml`) and copies it into
`dashboard/public/`. The dashboard is a small static Vite app deployed to
GitHub Pages on push to `main` by
[`.github/workflows/pages.yaml`](.github/workflows/pages.yaml).

```bash
just dashboard-dev
```
