//! The BDC-HM classes a KG term stands for: what a cohort criterion on the term searches
//! (Condition, MeasurementObservation, ...). BDC-Portal#204.
//!
//! The first rule that gives any class decides:
//! 1. `concept`: the term is a harmonized concept, used under these classes in the HV specs.
//! 2. `descendants`: the classes of the harmonized concepts under the term in the KG closure.
//! 3. `category`: the term's Biolink category, for the few categories that name one class
//!    (CATEGORY_CLASSES). Such a term has no concept under it, so a cohort query on it is
//!    accepted but matches only records coded below it that aren't concepts.
//!
//! A term with more than one class (rules 1 and 2 can give several) has no single criterion
//! type; the client has to ask which is meant. bdc-dp-middleware's scripts/build_term_closure.py
//! applies the same rules and the same category table.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::concepts::HarmonizedConcepts;

/// Biolink categories that stand for one BDC-HM class. Others are left out on purpose:
/// ChemicalEntity covers drugs and measured analytes alike (cholesterol), and anatomy or
/// NamedThing say nothing about the record.
pub const CATEGORY_CLASSES: &[(&str, &str)] = &[
    ("biolink:Disease", "Condition"),
    ("biolink:PhenotypicFeature", "Condition"),
    ("biolink:Drug", "DrugExposure"),
    ("biolink:Procedure", "Procedure"),
    ("biolink:ClinicalMeasurement", "MeasurementObservation"),
];

/// Which rule gave a term its classes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClassBasis {
    Concept,
    Descendants,
    Category,
}

/// A term's BDC-HM classes, sorted, and the rule that gave them.
#[derive(Debug, Clone, PartialEq)]
pub struct TermClasses {
    pub classes: Vec<String>,
    pub basis: ClassBasis,
}

pub fn category_class(category: Option<&str>) -> Option<&'static str> {
    let category = category?;
    CATEGORY_CLASSES
        .iter()
        .find(|(c, _)| *c == category)
        .map(|(_, class)| *class)
}

/// The classes for the term `curie` of Biolink `category`; None when no rule gives one.
pub fn term_classes(
    concepts: Option<&HarmonizedConcepts>,
    curie: &str,
    category: Option<&str>,
) -> Option<TermClasses> {
    if let Some(concepts) = concepts {
        if let Some(own) = concepts.get(curie).filter(|c| !c.bdchm_classes.is_empty()) {
            return Some(TermClasses {
                classes: sorted(own.bdchm_classes.iter().cloned()),
                basis: ClassBasis::Concept,
            });
        }
        let under = sorted(
            concepts
                .under(curie)
                .flat_map(|c| c.bdchm_classes.iter().cloned()),
        );
        if !under.is_empty() {
            return Some(TermClasses {
                classes: under,
                basis: ClassBasis::Descendants,
            });
        }
    }
    category_class(category).map(|class| TermClasses {
        classes: vec![class.to_string()],
        basis: ClassBasis::Category,
    })
}

fn sorted(classes: impl Iterator<Item = String>) -> Vec<String> {
    let mut classes: Vec<String> = classes.collect();
    classes.sort();
    classes.dedup();
    classes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::concepts::tests::{concept, sample, under};
    use crate::concepts::{HarmonizedConcepts, Meta};

    #[test]
    fn a_concept_keeps_its_own_classes() {
        let c = sample();
        let t = term_classes(Some(&c), "MONDO:0005044", Some("biolink:Disease")).unwrap();
        assert_eq!(
            (t.classes, t.basis),
            (vec!["Condition".into()], ClassBasis::Concept)
        );
    }

    #[test]
    fn a_term_above_concepts_takes_their_classes() {
        let c = sample();
        let t = term_classes(Some(&c), "MONDO:0000001", Some("biolink:NamedThing")).unwrap();
        assert_eq!(t.basis, ClassBasis::Descendants);
        assert_eq!(t.classes, vec!["Condition".to_string()]);
    }

    #[test]
    fn a_term_with_no_concept_under_it_falls_back_to_its_category() {
        let c = sample();
        let t = term_classes(Some(&c), "MONDO:0007915", Some("biolink:Disease")).unwrap();
        assert_eq!(
            (t.classes, t.basis),
            (vec!["Condition".into()], ClassBasis::Category)
        );
        let drug = term_classes(None, "CHEBI:1", Some("biolink:Drug")).unwrap();
        assert_eq!(drug.classes, vec!["DrugExposure".to_string()]);
    }

    #[test]
    fn a_term_above_concepts_of_two_classes_has_both() {
        let mut ldl = under(
            concept("OBA:2", Some("LDL amount"), &["FHS"], &["ldl"]),
            &[("UBERON:0000178", "blood")],
        );
        ldl.bdchm_classes = vec!["MeasurementObservation".into()];
        let anemia = under(
            concept("MONDO:2", Some("anemia"), &["FHS"], &["anemia"]),
            &[("UBERON:0000178", "blood")],
        );
        let c = HarmonizedConcepts::new(vec![ldl, anemia], Meta::default()).unwrap();
        let t = term_classes(Some(&c), "UBERON:0000178", Some("biolink:AnatomicalEntity")).unwrap();
        assert_eq!(
            t.classes,
            vec!["Condition".to_string(), "MeasurementObservation".into()]
        );
    }

    #[test]
    fn categories_that_name_no_class_give_none() {
        for category in [
            "biolink:ChemicalEntity",
            "biolink:AnatomicalEntity",
            "biolink:NamedThing",
        ] {
            assert!(
                term_classes(None, "X:1", Some(category)).is_none(),
                "{category}"
            );
        }
        assert!(term_classes(None, "X:1", None).is_none());
    }
}
