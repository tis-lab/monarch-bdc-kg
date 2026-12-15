"""scripts/bonobo_kgx.py: which BONOBO band targets become edges, and with what predicate."""

import importlib.util
import json
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parent.parent
spec = importlib.util.spec_from_file_location("bonobo_kgx", ROOT / "scripts" / "bonobo_kgx.py")
bonobo_kgx = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bonobo_kgx)


def target(curie, relation, label="t"):
    return {"preferred_term": label, "term": {"id": curie, "label": label}, "relation": relation}


RECORD = {
    "id": "bonobo:lipids",
    "annotations": [
        {
            "subject": {"loinc_term": {"id": "LOINC:13457-7", "label": "LDL"}},
            "reference_ranges": [{
                "evidence": [{"reference": "PMID:1", "supports": "SUPPORT"},
                             {"reference": "PMID:2", "supports": "REFUTE"}],
                "bands": [
                    {"outcome": "NORMAL", "phenotype_targets": [target("HP:0003141", "RULES_OUT")]},
                    {"outcome": "GRADE", "phenotype_targets": [target("HP:0003141", "INDICATES")]},
                    {"outcome": "HIGH", "phenotype_targets": [target("HP:0003141", "INDICATES")],
                     "disease_targets": [target("MONDO:0005010", "INCREASES_RISK_OF")]},
                    {"outcome": "LOW", "phenotype_targets": [target("HP:0003563", "INDICATES")],
                     "evidence": [{"reference": "DOI:10.1/x", "supports": "SUPPORT"},
                                  {"reference": "url:https://example.org", "supports": "SUPPORT"}]},
                    {"outcome": "HIGH", "phenotype_targets": [target("HP:9", "ARGUES_AGAINST"),
                                                              target("HP:8", "UNINFORMATIVE"),
                                                              {"preferred_term": "no term", "relation": "INDICATES"}]},
                ],
            }],
        },
        {"subject": {"derived_from": [{"loinc_term": {"id": "LOINC:1-1"}}]},  # no LOINC code of its own
         "reference_ranges": [{"bands": [{"outcome": "HIGH",
                                          "phenotype_targets": [target("HP:7", "INDICATES")]}]}]},
    ],
}


def test_band_targets_become_edges_by_relation_and_outcome():
    nodes, edges, stats = bonobo_kgx.convert([("annotations/lipids.yaml", RECORD)])
    assert [(e["subject"], e["predicate"], e["object"], e["publications"]) for e in edges] == [
        ("LOINC:13457-7", "biolink:associated_with_increased_likelihood_of", "MONDO:0005010", ["PMID:1"]),
        ("LOINC:13457-7", "biolink:correlated_with", "HP:0003141", ["PMID:1"]),
        ("LOINC:13457-7", "biolink:negatively_correlated_with", "HP:0003563", ["DOI:10.1/x", "PMID:1"]),
        ("LOINC:13457-7", "biolink:positively_correlated_with", "HP:0003141", ["PMID:1"]),
    ]
    assert {e["primary_knowledge_source"] for e in edges} == {"infores:bonobo"}
    assert len({e["id"] for e in edges}) == 4
    assert {n["id"]: n["category"] for n in nodes} == {
        "HP:0003141": ["biolink:PhenotypicFeature"], "HP:0003563": ["biolink:PhenotypicFeature"],
        "LOINC:13457-7": ["biolink:ClinicalMeasurement"], "MONDO:0005010": ["biolink:Disease"],
    }
    assert stats["skipped"] == {"RULES_OUT target": 1, "ARGUES_AGAINST target": 1, "UNINFORMATIVE target": 1,
                                "target without a term": 1, "subject without a LOINC code": 1}


def test_edge_ids_are_stable():
    _, first, _ = bonobo_kgx.convert([("a.yaml", RECORD)])
    _, second, _ = bonobo_kgx.convert([("a.yaml", RECORD)])
    assert [e["id"] for e in first] == [e["id"] for e in second]


def test_an_unknown_relation_fails():
    with pytest.raises(ValueError, match="SUGGESTS"):
        bonobo_kgx.predicate("SUGGESTS", "HIGH")


def test_writes_kgx_from_a_local_checkout(tmp_path):
    annotations = tmp_path / "annotations"
    annotations.mkdir()
    (annotations / "lipids.yaml").write_text(yaml.safe_dump(RECORD))
    out = tmp_path / "out"
    assert bonobo_kgx.main(["--annotations-dir", str(annotations), "--output-dir", str(out)]) == 0
    edges = [json.loads(line) for line in (out / bonobo_kgx.EDGES_FILE).read_text().splitlines()]
    nodes = [json.loads(line) for line in (out / bonobo_kgx.NODES_FILE).read_text().splitlines()]
    assert len(edges) == 4 and len(nodes) == 4
    assert json.loads((out / "bonobo-source.json").read_text())["edges"] == 4
