-- One harmonized concept per concept code: the input to bdc-search's /bdc routes, exported as
-- JSONL by `just search-index`. Rows follow the middleware's harmonized index (schemaVersion 2,
-- tis-lab/bdc-dp-middleware tools/build_harmonized_index.py) so it can load them unchanged:
-- one entry per CURIE across BDCHM classes, studies that assign it, and the spec files
-- (variableName) that carry it. kgNodeId and kgCategory are additions it ignores.
--
-- conceptLabel is the KG's label for the code, read from `search_nodes` (defined by
-- scripts/export_search.py) so restricted labels are blank while the KG link is kept.
-- displayLabel is the label, else the CURIE: never null and never a spec file name.
--
-- ancestors are the terms a concept is under, as {id, label}: the concept code, the KG nodes it
-- is or maps to by exactMatch (its anchors, varlib.concept_anchor), and every term above
-- those in the KG closure (rdfs:subClassOf, part of BFO:0000050, has phenotype affecting
-- UPHENO:0000001; monarch-ingest builds the closure over just those three). They are what queries match against. Each one is
-- an (ancestor, descendant) row of the cohort builder's term_closure (bdc-dp-middleware#24).
--
-- descendants are the other harmonized concepts under this one: concepts whose ancestors
-- include this concept's code or one of its anchors. They are what responses return.
--
-- parents and children are the one-hop version of that, among harmonized concepts only: the
-- nearest concepts above and below, with no other concept between. Two concepts under each
-- other (sharing an anchor) are equivalents, not parent and child.
--
-- anchors are the KG nodes the concept is or maps to by exactMatch (varlib.concept_anchor).
--
-- Labels come from `search_nodes`, like conceptLabel; a term the KG doesn't label has none.
--
-- The concept key (prefix upper-cased) and the CURIE pattern must match search/src/concepts.rs.
WITH classed AS (
    SELECT
        c.id,
        c.code,
        c.bdchm_class,
        CASE WHEN position(':' IN c.code) > 0
             THEN upper(split_part(c.code, ':', 1)) || substr(c.code, position(':' IN c.code))
             ELSE c.code END AS concept_key,
        CASE c.bdchm_class
            WHEN 'Condition' THEN 'condition'
            WHEN 'MeasurementObservation' THEN 'observation'
            WHEN 'Observation' THEN 'observation'
            WHEN 'SdohObservation' THEN 'observation'
            WHEN 'DrugExposure' THEN 'drugexposure'
            WHEN 'Procedure' THEN 'procedure'
            WHEN 'Exposure' THEN 'exposure'
        END AS bdchm_type,
        CASE c.bdchm_class
            WHEN 'Condition' THEN 'condition_concept'
            WHEN 'DrugExposure' THEN 'drug_concept'
            WHEN 'Procedure' THEN 'procedure_concept'
            WHEN 'Exposure' THEN 'exposure_concept'
            ELSE 'observation_type'
        END AS concept_slot
    FROM varlib.concept c
    -- CURIEs only, as the middleware's builder does (drops coded values like EDUCATIONAL_ATTAINMENT)
    WHERE regexp_matches(c.code, '^[A-Za-z][A-Za-z0-9._-]*:[A-Za-z0-9._-]+$')
),
sourced AS (
    SELECT
        k.concept_key,
        k.code,
        k.bdchm_class,
        k.concept_slot,
        cs.cohort AS study,
        'priority_variables_transform/' || cs.source_file AS source_file,
        regexp_extract(cs.source_file, '([^/]+)\.yaml$', 1) AS variable_name
    FROM classed k
    JOIN varlib.concept_source cs ON cs.concept_id = k.id
    -- a study can be listed without a spec file; it still counts toward studies
    WHERE cs.cohort IS NOT NULL
),
carriers AS (
    SELECT concept_key, variable_name, list(DISTINCT study ORDER BY study) AS studies
    FROM sourced
    WHERE variable_name IS NOT NULL
    GROUP BY concept_key, variable_name
),
anchors AS (
    SELECT DISTINCT k.concept_key, a.node_id
    FROM classed k
    JOIN varlib.concept_anchor a ON a.concept_id = k.id AND a.node_id IS NOT NULL
),
anchored AS (
    -- the anchors themselves, even where the KG has no hierarchy for them (LOINC)
    SELECT concept_key, node_id AS ancestor FROM anchors
    UNION
    SELECT a.concept_key, cl.object_id
    FROM anchors a
    JOIN main.closure cl ON cl.subject_id = a.node_id
),
concept_ids AS (
    SELECT concept_key, min(code) AS id FROM classed GROUP BY concept_key
),
ancestor_ids AS (
    SELECT concept_key, id FROM concept_ids
    UNION
    SELECT concept_key, ancestor FROM anchored
),
ancestor_terms AS (
    SELECT a.concept_key, list({'id': a.id, 'label': nullif(trim(n.name), '')} ORDER BY a.id) AS terms
    FROM ancestor_ids a
    LEFT JOIN search_nodes n ON n.id = a.id
    GROUP BY a.concept_key
),
-- the ids a concept is: its code and its anchors
equivalents AS (
    SELECT concept_key, id FROM concept_ids
    UNION
    SELECT concept_key, node_id FROM anchors
),
descendant_keys AS (
    SELECT DISTINCT e.concept_key, d.concept_key AS descendant_key
    FROM equivalents e
    JOIN ancestor_ids d ON CASE WHEN position(':' IN d.id) > 0 THEN upper(split_part(d.id, ':', 1)) || substr(d.id, position(':' IN d.id)) ELSE d.id END = CASE WHEN position(':' IN e.id) > 0 THEN upper(split_part(e.id, ':', 1)) || substr(e.id, position(':' IN e.id)) ELSE e.id END
    WHERE d.concept_key <> e.concept_key
      AND d.concept_key IN (SELECT concept_key FROM sourced)
),
kg AS (
    SELECT
        upper(split_part(id, ':', 1)) || substr(id, position(':' IN id)) AS concept_key,
        id,
        nullif(trim(name), '') AS name,
        category
    FROM search_nodes
    WHERE position(':' IN id) > 0
    -- one node per key, so label, id and category always come from the same node: a labelled
    -- node first, then the lowest id
    QUALIFY row_number() OVER (PARTITION BY concept_key ORDER BY nullif(trim(name), '') IS NULL, id) = 1
),
descendant_terms AS (
    SELECT dk.concept_key, list({'id': ci.id, 'label': l.name} ORDER BY ci.id) AS terms
    FROM descendant_keys dk
    JOIN concept_ids ci ON ci.concept_key = dk.descendant_key
    LEFT JOIN kg l ON l.concept_key = dk.descendant_key
    GROUP BY dk.concept_key
),
-- strictly under: sourced on both sides, and not equivalent
strictly_under AS (
    SELECT dk.concept_key, dk.descendant_key
    FROM descendant_keys dk
    WHERE dk.concept_key IN (SELECT concept_key FROM sourced)
      AND NOT EXISTS (SELECT 1 FROM descendant_keys r
                      WHERE r.concept_key = dk.descendant_key AND r.descendant_key = dk.concept_key)
),
direct AS (
    SELECT s.concept_key, s.descendant_key
    FROM strictly_under s
    WHERE NOT EXISTS (SELECT 1 FROM strictly_under a JOIN strictly_under b
                        ON b.concept_key = a.descendant_key
                      WHERE a.concept_key = s.concept_key AND b.descendant_key = s.descendant_key)
),
child_terms AS (
    SELECT d.concept_key, list({'id': ci.id, 'label': l.name} ORDER BY ci.id) AS terms
    FROM direct d
    JOIN concept_ids ci ON ci.concept_key = d.descendant_key
    LEFT JOIN kg l ON l.concept_key = d.descendant_key
    GROUP BY d.concept_key
),
parent_terms AS (
    SELECT d.descendant_key AS concept_key, list({'id': ci.id, 'label': l.name} ORDER BY ci.id) AS terms
    FROM direct d
    JOIN concept_ids ci ON ci.concept_key = d.concept_key
    LEFT JOIN kg l ON l.concept_key = d.concept_key
    GROUP BY d.descendant_key
),
anchor_terms AS (
    SELECT a.concept_key, list({'id': a.node_id, 'label': nullif(trim(n.name), '')} ORDER BY a.node_id) AS terms
    FROM anchors a
    LEFT JOIN search_nodes n ON n.id = a.node_id
    GROUP BY a.concept_key
)
SELECT
    min(k.code) AS "conceptType",
    any_value(l.name) AS "conceptLabel",
    coalesce(any_value(l.name), min(k.code)) AS "displayLabel",
    CASE WHEN count(DISTINCT k.bdchm_type) = 1 THEN any_value(k.bdchm_type) END AS "bdchmType",
    list(DISTINCT k.bdchm_class ORDER BY k.bdchm_class) AS "bdchmClasses",
    (SELECT list({'study': s.study, 'bdchmClass': s.bdchm_class, 'conceptSlot': s.concept_slot,
                  'sourceFile': s.source_file}
                 ORDER BY s.study, s.bdchm_class, s.concept_slot, s.source_file)
     FROM (SELECT DISTINCT study, bdchm_class, concept_slot, source_file
           FROM sourced s WHERE s.concept_key = k.concept_key AND s.source_file IS NOT NULL) s) AS "sourceMappings",
    (SELECT count(DISTINCT study) FROM sourced s WHERE s.concept_key = k.concept_key) AS "studyCount",
    (SELECT list(DISTINCT study ORDER BY study) FROM sourced s WHERE s.concept_key = k.concept_key) AS "studies",
    (SELECT list({'variableName': v.variable_name, 'variableLabel': NULL::VARCHAR, 'studies': v.studies}
                 ORDER BY v.variable_name)
     FROM carriers v WHERE v.concept_key = k.concept_key) AS "variables",
    any_value(l.id) AS "kgNodeId",
    any_value(l.category) AS "kgCategory",
    any_value(an.terms) AS "ancestors",
    coalesce(any_value(de.terms), []::STRUCT(id VARCHAR, label VARCHAR)[]) AS "descendants",
    coalesce(any_value(pa.terms), []::STRUCT(id VARCHAR, label VARCHAR)[]) AS "parents",
    coalesce(any_value(ch.terms), []::STRUCT(id VARCHAR, label VARCHAR)[]) AS "children",
    coalesce(any_value(anc.terms), []::STRUCT(id VARCHAR, label VARCHAR)[]) AS "anchors"
FROM classed k
LEFT JOIN kg l ON l.concept_key = k.concept_key
LEFT JOIN ancestor_terms an ON an.concept_key = k.concept_key
LEFT JOIN descendant_terms de ON de.concept_key = k.concept_key
LEFT JOIN parent_terms pa ON pa.concept_key = k.concept_key
LEFT JOIN child_terms ch ON ch.concept_key = k.concept_key
LEFT JOIN anchor_terms anc ON anc.concept_key = k.concept_key
GROUP BY k.concept_key
HAVING "studyCount" > 0
ORDER BY "conceptType"
