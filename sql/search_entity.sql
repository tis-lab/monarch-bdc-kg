-- One search document per KG node: the input to `bdc-search index`, exported as JSONL by
-- scripts/export_search.py (`just search-index`). Fields follow Monarch's entity core
-- (monarch-app SearchResult).
--
-- Reads `search_nodes`, which the export script defines over `nodes` with the labels of
-- restricted sources blanked (varlib.yaml restricted_label_sources), so the index never
-- redistributes them.
--
-- ancestors is the node and every term above it in the KG closure (rdfs:subClassOf, part of
-- BFO:0000050, has phenotype affecting UPHENO:0000001; monarch-ingest builds it over just those): what
-- `ancestor=` matches. It's indexed, not returned.
--
-- parents and children are the node's direct neighbours in the hierarchy, as {id, label,
-- predicate}: its biolink:subclass_of and biolink:part_of edges, out and in. Every child is
-- listed, however many. Only /v3/api/entity/{id} returns them. (has phenotype affecting is in
-- the closure only: the KG has no direct edges for it.)
WITH hierarchy AS (
    SELECT DISTINCT h.subject, h.predicate, h.object
    FROM edges h
    WHERE h.predicate IN ('biolink:subclass_of', 'biolink:part_of') AND h.subject <> h.object
),
parents AS (
    SELECT h.subject AS id,
           list({'id': h.object, 'label': nullif(trim(o.name), ''), 'predicate': h.predicate}
                ORDER BY h.object, h.predicate) AS terms
    FROM hierarchy h
    LEFT JOIN search_nodes o ON o.id = h.object
    GROUP BY h.subject
),
children AS (
    SELECT h.object AS id,
           list({'id': h.subject, 'label': nullif(trim(s.name), ''), 'predicate': h.predicate}
                ORDER BY h.subject, h.predicate) AS terms
    FROM hierarchy h
    LEFT JOIN search_nodes s ON s.id = h.subject
    GROUP BY h.object
)
SELECT
    n.id,
    category,
    name,
    full_name,
    symbol,
    description,
    xref,
    synonym,
    exact_synonym,
    broad_synonym,
    narrow_synonym,
    related_synonym,
    coalesce(lower(deprecated) = 'true', false) AS deprecated,
    in_taxon,
    in_taxon_label,
    iri,
    same_as,
    subsets,
    provided_by,
    file_source,
    namespace,
    type,
    -- Monarch's static boosts (monarch-app entity_boost): disease x1.3, phenotype x1.1,
    -- human gene x1.1, deprecated x0.1. Query-dependent boosts are applied by bdc-search.
    CASE
        WHEN category = 'biolink:Disease' THEN 1.3
        WHEN category = 'biolink:PhenotypicFeature' THEN 1.1
        WHEN category = 'biolink:Gene' AND in_taxon = 'NCBITaxon:9606' THEN 1.1
        ELSE 1.0
    END
    * CASE WHEN coalesce(lower(deprecated) = 'true', false) THEN 0.1 ELSE 1.0 END AS static_boost,
    list_distinct(list_concat([n.id], coalesce(c.ancestors, []))) AS ancestors,
    p.terms AS parents,
    ch.terms AS children
FROM search_nodes n
LEFT JOIN parents p ON p.id = n.id
LEFT JOIN children ch ON ch.id = n.id
LEFT JOIN (
    SELECT subject_id, list(DISTINCT object_id) AS ancestors
    FROM closure
    GROUP BY subject_id
) c ON c.subject_id = n.id
