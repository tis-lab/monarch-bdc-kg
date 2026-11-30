-- One (ancestor, descendant) row per entry of each harmonized concept's `ancestors`: the rows of
-- the cohort builder's catalog.term_closure (bdc-dp-middleware#24). Each concept is its own
-- descendant. Reads `search_concept`, the concepts scripts/export_search.py just exported.
SELECT DISTINCT a.id AS ancestor, "conceptType" AS descendant
FROM search_concept, unnest(ancestors) AS t(a)
ORDER BY ancestor, descendant
