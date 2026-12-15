#!/usr/bin/env python3
"""BONOBO's LOINC → HP and LOINC → MONDO associations, as KGX for the BDC overlay.

BONOBO (monarch-initiative/bonobo) records what a LOINC result means: each
measurement carries reference ranges, each range carries bands (numeric
intervals or nominal outcomes), and each band names HP phenotype and MONDO
disease targets with a relation. BONOBO's own KGX export links records to
terms and does not reach band targets yet, so this script reads the YAML
records at a pinned git ref and writes one edge per (LOINC code, target,
predicate):

  relation           band outcome      predicate
  INDICATES          HIGH              biolink:positively_correlated_with
  INDICATES          LOW               biolink:negatively_correlated_with
  INDICATES          anything else     biolink:correlated_with
  INCREASES_RISK_OF  any               biolink:associated_with_increased_likelihood_of
  RULES_OUT, ARGUES_AGAINST, UNINFORMATIVE   no edge

HIGH and LOW follow loinc2hpo's convention in the base graph: a high result
positively correlated with the phenotype it indicates, a low result
negatively. A band that rules a target out says nothing about the measurement
as a whole (the LDL band below 100 mg/dL rules out elevated LDL, and the
measurement is still the one that indicates it), so it gives no edge.

Edges carry the PMIDs and DOIs cited on the bands and ranges behind them
(evidence that refutes the claim aside), and BONOBO's provenance:
primary_knowledge_source infores:bonobo, knowledge_level knowledge_assertion,
agent_type manual_validation_of_automated_agent. BONOBO is AI-curated and its
records are DRAFT or PROPOSED; review happens through pull requests there.

Usage:
    bonobo_kgx.py --ref <git sha or tag> --output-dir data/bonobo-release
    bonobo_kgx.py --annotations-dir ../bonobo/annotations --output-dir ...   # a local checkout
"""

import argparse
import hashlib
import io
import json
import subprocess
import sys
import tarfile
from collections import defaultdict
from pathlib import Path

import yaml

REPO = "monarch-initiative/bonobo"
SOURCE = "infores:bonobo"
NODES_FILE = "bonobo_loinc_nodes.jsonl"
EDGES_FILE = "bonobo_loinc_edges.jsonl"

TARGETS = {"phenotype_targets": "biolink:PhenotypicFeature", "disease_targets": "biolink:Disease"}
RISK = "biolink:associated_with_increased_likelihood_of"
BY_OUTCOME = {"HIGH": "biolink:positively_correlated_with", "LOW": "biolink:negatively_correlated_with"}
CORRELATED = "biolink:correlated_with"
NO_EDGE = {"RULES_OUT", "ARGUES_AGAINST", "UNINFORMATIVE"}
CITABLE = ("PMID:", "DOI:")


def predicate(relation: str, outcome: str | None) -> str | None:
    if relation in NO_EDGE:
        return None
    if relation == "INCREASES_RISK_OF":
        return RISK
    if relation == "INDICATES":
        return BY_OUTCOME.get(outcome or "", CORRELATED)
    raise ValueError(f"unknown BONOBO target relation {relation!r}")


def citations(*holders: dict) -> set[str]:
    refs = set()
    for holder in holders:
        for item in holder.get("evidence") or []:
            ref = item.get("reference") or ""
            if ref.startswith(CITABLE) and item.get("supports") != "REFUTE":
                refs.add(ref)
    return refs


def records_from_ref(ref: str) -> list[tuple[str, dict]]:
    """(path, record) for every annotations/*.yaml in the repo at `ref`. The repo is private,
    so this goes through `gh api` and needs a gh login with read access to it."""
    data = subprocess.run(["gh", "api", f"repos/{REPO}/tarball/{ref}"], check=True, capture_output=True).stdout
    records = []
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as tar:
        for member in tar.getmembers():
            parts = Path(member.name).parts
            if member.isfile() and len(parts) == 3 and parts[1] == "annotations" and parts[2].endswith(".yaml"):
                records.append((f"annotations/{parts[2]}", yaml.safe_load(tar.extractfile(member).read())))
    if not records:
        raise SystemExit(f"no annotations/*.yaml in {REPO}@{ref}")
    return sorted(records, key=lambda r: r[0])


def records_from_dir(path: Path) -> list[tuple[str, dict]]:
    return [(f"annotations/{p.name}", yaml.safe_load(p.read_text(encoding="utf-8")))
            for p in sorted(path.glob("*.yaml"))]


def convert(records: list[tuple[str, dict]]) -> tuple[list[dict], list[dict], dict]:
    """KGX nodes and edges, sorted, and counts for the log."""
    edges: dict[tuple[str, str, str], set[str]] = defaultdict(set)
    nodes: dict[str, dict] = {}
    skipped = defaultdict(int)
    for _path, record in records:
        for annotation in record.get("annotations") or []:
            loinc = (annotation.get("subject") or {}).get("loinc_term") or {}
            if not str(loinc.get("id", "")).startswith("LOINC:"):
                skipped["subject without a LOINC code"] += 1
                continue
            for rng in annotation.get("reference_ranges") or []:
                for band in rng.get("bands") or []:
                    for slot, category in TARGETS.items():
                        for target in band.get(slot) or []:
                            term = target.get("term") or {}
                            if not term.get("id"):
                                skipped["target without a term"] += 1
                                continue
                            pred = predicate(target["relation"], band.get("outcome"))
                            if pred is None:
                                skipped[f"{target['relation']} target"] += 1
                                continue
                            edges[(loinc["id"], pred, term["id"])] |= citations(rng, band, target)
                            nodes.setdefault(loinc["id"], {"id": loinc["id"], "name": loinc.get("label"),
                                                           "category": ["biolink:ClinicalMeasurement"]})
                            nodes.setdefault(term["id"], {"id": term["id"], "name": term.get("label"),
                                                          "category": [category]})
    edge_rows = []
    for (subject, pred, obj), pubs in sorted(edges.items()):
        edge_rows.append({
            "id": "bonobo:" + hashlib.sha256(f"{subject}|{pred}|{obj}".encode()).hexdigest()[:16],
            "subject": subject,
            "predicate": pred,
            "object": obj,
            "category": ["biolink:Association"],
            "primary_knowledge_source": SOURCE,
            "knowledge_level": "knowledge_assertion",
            "agent_type": "manual_validation_of_automated_agent",
            "publications": sorted(pubs),
        })
    stats = {"records": len(records), "edges": len(edge_rows), "nodes": len(nodes),
             "by_predicate": dict(sorted(_count(e["predicate"] for e in edge_rows).items())),
             "by_object_prefix": dict(sorted(_count(e["object"].split(":")[0] for e in edge_rows).items())),
             "loinc_codes": len({e["subject"] for e in edge_rows}), "skipped": dict(skipped)}
    return [nodes[k] for k in sorted(nodes)], edge_rows, stats


def _count(values) -> dict[str, int]:
    out: dict[str, int] = defaultdict(int)
    for v in values:
        out[v] += 1
    return out


def write_jsonl(path: Path, rows: list[dict]) -> None:
    with open(path, "w", encoding="utf-8") as fh:
        for row in rows:
            fh.write(json.dumps({k: v for k, v in row.items() if v not in (None, [])}) + "\n")


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    where = parser.add_mutually_exclusive_group(required=True)
    where.add_argument("--ref", help=f"git sha or tag of {REPO} to read")
    where.add_argument("--annotations-dir", type=Path, help="a local checkout's annotations/ folder")
    parser.add_argument("--output-dir", type=Path, required=True)
    args = parser.parse_args(argv)

    records = records_from_ref(args.ref) if args.ref else records_from_dir(args.annotations_dir)
    nodes, edges, stats = convert(records)
    args.output_dir.mkdir(parents=True, exist_ok=True)
    write_jsonl(args.output_dir / NODES_FILE, nodes)
    write_jsonl(args.output_dir / EDGES_FILE, edges)
    stats["bonobo_ref"] = args.ref or str(args.annotations_dir)
    (args.output_dir / "bonobo-source.json").write_text(json.dumps(stats, indent=2) + "\n")
    print(json.dumps(stats, indent=2), file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
