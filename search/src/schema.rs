//! The entity index: Monarch's Solr entity core fields, plus a stored copy of each document in
//! Monarch's response shape and its static boost.
//!
//! Like Monarch's Solr copyFields, one source column feeds several index fields, one per way of
//! matching it:
//!
//!   name, symbol, synonym   ->  <col> (exact), <col>_t (text), <col>_ac (prefix)
//!   in_taxon_label, description  ->  <col>_t (text)
//!   id, category, exact_synonym, xref  ->  <col> (exact)
//!   ancestors  ->  ancestor (exact): the node and every term above it, for the `ancestor` filter
//!   parents, children  ->  stored_hierarchy (stored only): returned by `/entity/{id}` alone,
//!   so search hits stay small however many children a term has
//!
//! The query side of that table, with the boosts, is monarch::QUERY_FIELDS.

use serde::{Deserialize, Serialize};
use tantivy::schema::{
    Field, IndexRecordOption, Schema, TextFieldIndexing, TextOptions, FAST, STORED, STRING,
};
use tantivy::{doc, TantivyDocument};
use utoipa::ToSchema;

use crate::analysis::{AUTOCOMPLETE, TEXT};
use crate::term_class::ClassBasis;

/// One KG node, as sql/search_entity.sql exports it and as `/autocomplete` returns it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct Entity {
    pub id: String,
    pub category: Option<String>,
    pub name: Option<String>,
    pub full_name: Option<String>,
    pub symbol: Option<String>,
    pub description: Option<String>,
    pub xref: Option<Vec<String>>,
    pub synonym: Option<Vec<String>>,
    pub exact_synonym: Option<Vec<String>>,
    pub broad_synonym: Option<Vec<String>>,
    pub narrow_synonym: Option<Vec<String>>,
    pub related_synonym: Option<Vec<String>>,
    pub deprecated: Option<bool>,
    pub in_taxon: Option<String>,
    pub in_taxon_label: Option<String>,
    pub iri: Option<String>,
    pub same_as: Option<Vec<String>>,
    pub subsets: Option<Vec<String>>,
    pub provided_by: Option<String>,
    pub file_source: Option<String>,
    pub namespace: Option<String>,
    #[serde(rename = "type")]
    pub type_: Option<String>,
    /// Monarch's node-level boosts, computed in sql/search_entity.sql. Read on export, kept in
    /// the index as a fast field, never returned.
    #[serde(default = "no_boost", skip_serializing)]
    #[schema(ignore)]
    pub static_boost: f64,
    /// The node and every superclass of it, from sql/search_entity.sql: what the `ancestor`
    /// filter matches. Indexed, never returned.
    #[serde(default, skip_serializing)]
    #[schema(ignore)]
    pub ancestors: Option<Vec<String>>,
    /// Direct neighbours in the hierarchy, from sql/search_entity.sql. Stored apart from the
    /// entity and returned only by `/entity/{id}` (EntityDetail).
    #[serde(default, skip_serializing)]
    #[schema(ignore)]
    pub parents: Option<Vec<Relative>>,
    #[serde(default, skip_serializing)]
    #[schema(ignore)]
    pub children: Option<Vec<Relative>>,
}

/// A term one hop away in the hierarchy, and the edge that links them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Relative {
    #[schema(example = "MONDO:0004995")]
    pub id: String,
    pub label: Option<String>,
    /// biolink:subclass_of or biolink:part_of
    #[schema(example = "biolink:subclass_of")]
    pub predicate: String,
}

/// `/entity/{id}`: the entity, plus its direct parents and every direct child. Search hits
/// leave these out.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct EntityDetail {
    #[serde(flatten)]
    pub entity: Entity,
    /// What this term is directly a subclass or part of
    pub parents: Vec<Relative>,
    /// Every term directly a subclass or part of this one
    pub children: Vec<Relative>,
    /// As on search hits: the BDC-HM classes a cohort criterion on this term searches
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bdchm_classes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bdchm_class_basis: Option<ClassBasis>,
}

/// What `stored_hierarchy` holds.
#[derive(Serialize, Deserialize, Default)]
pub struct Hierarchy {
    pub parents: Vec<Relative>,
    pub children: Vec<Relative>,
}

fn no_boost() -> f64 {
    1.0
}

/// How a query word is matched against a field, mirroring Monarch's Solr field types.
#[derive(Debug, Clone, Copy)]
pub enum SolrFieldType {
    /// Solr `string`: the whole value is one case-sensitive term.
    Exact,
    /// Solr `text` (`*_t`): words, folded, lower-cased, plurals stripped.
    Text,
    /// Solr `autocomplete` (`*_ac`): word prefixes.
    Autocomplete,
}

/// Handles to the index's fields, looked up by name once when the index is opened.
#[derive(Clone)]
pub struct Fields {
    pub id: Field,
    pub category: Field,
    pub name: Field,
    pub name_t: Field,
    pub name_ac: Field,
    pub symbol: Field,
    pub symbol_t: Field,
    pub symbol_ac: Field,
    pub synonym: Field,
    pub synonym_t: Field,
    pub synonym_ac: Field,
    pub exact_synonym: Field,
    pub in_taxon_label_t: Field,
    pub description_t: Field,
    pub xref: Field,
    pub ancestor: Field,
    pub static_boost: Field,
    /// The whole entity as JSON, returned as is.
    pub stored_entity: Field,
    /// Parents and children as JSON (Hierarchy), read only by `/entity/{id}`.
    pub stored_hierarchy: Field,
}

pub const STATIC_BOOST: &str = "static_boost";

/// The index layout this build of bdc-search reads. Bump it whenever fields change: the server
/// refuses an index built for another layout, with a message, instead of failing on a missing
/// field.
pub const SCHEMA_VERSION: u32 = 4;

pub fn build() -> Schema {
    let mut builder = Schema::builder();
    let text = TextOptions::default().set_indexing_options(
        TextFieldIndexing::default()
            .set_tokenizer(TEXT)
            .set_index_option(IndexRecordOption::WithFreqsAndPositions),
    );
    let autocomplete = TextOptions::default().set_indexing_options(
        TextFieldIndexing::default()
            .set_tokenizer(AUTOCOMPLETE)
            .set_index_option(IndexRecordOption::WithFreqs)
            // tantivy counts every prefix toward a field's length, where Lucene's
            // discountOverlaps counts only word positions; without norms, long names and
            // synonym lists aren't penalized for their prefixes.
            .set_fieldnorms(false),
    );
    for name in [
        "id",
        "category",
        "name",
        "symbol",
        "synonym",
        "exact_synonym",
        "xref",
        "ancestor",
    ] {
        builder.add_text_field(name, STRING);
    }
    for name in [
        "name_t",
        "symbol_t",
        "synonym_t",
        "in_taxon_label_t",
        "description_t",
    ] {
        builder.add_text_field(name, text.clone());
    }
    for name in ["name_ac", "symbol_ac", "synonym_ac"] {
        builder.add_text_field(name, autocomplete.clone());
    }
    builder.add_f64_field(STATIC_BOOST, FAST);
    builder.add_text_field("stored_entity", STORED);
    builder.add_text_field("stored_hierarchy", STORED);
    builder.build()
}

impl Fields {
    pub fn new(schema: &Schema) -> tantivy::Result<Fields> {
        let f = |name: &str| schema.get_field(name);
        Ok(Fields {
            id: f("id")?,
            category: f("category")?,
            name: f("name")?,
            name_t: f("name_t")?,
            name_ac: f("name_ac")?,
            symbol: f("symbol")?,
            symbol_t: f("symbol_t")?,
            symbol_ac: f("symbol_ac")?,
            synonym: f("synonym")?,
            synonym_t: f("synonym_t")?,
            synonym_ac: f("synonym_ac")?,
            exact_synonym: f("exact_synonym")?,
            in_taxon_label_t: f("in_taxon_label_t")?,
            description_t: f("description_t")?,
            xref: f("xref")?,
            ancestor: f("ancestor")?,
            static_boost: f(STATIC_BOOST)?,
            stored_entity: f("stored_entity")?,
            stored_hierarchy: f("stored_hierarchy")?,
        })
    }
}

/// One entity as an index document: each source column into its index fields (the table at
/// the top of this file).
pub fn to_document(f: &Fields, e: &Entity) -> anyhow::Result<TantivyDocument> {
    let mut d = doc!(f.id => e.id.clone(), f.static_boost => e.static_boost);
    let mut add = |fields: &[Field], value: &str| {
        for &field in fields {
            d.add_text(field, value);
        }
    };
    if let Some(v) = &e.category {
        add(&[f.category], v);
    }
    if let Some(v) = &e.name {
        add(&[f.name, f.name_t, f.name_ac], v);
    }
    if let Some(v) = &e.symbol {
        add(&[f.symbol, f.symbol_t, f.symbol_ac], v);
    }
    for v in e.synonym.iter().flatten() {
        add(&[f.synonym, f.synonym_t, f.synonym_ac], v);
    }
    for v in e.exact_synonym.iter().flatten() {
        add(&[f.exact_synonym], v);
    }
    if let Some(v) = &e.in_taxon_label {
        add(&[f.in_taxon_label_t], v);
    }
    if let Some(v) = &e.description {
        add(&[f.description_t], v);
    }
    for v in e.xref.iter().flatten() {
        add(&[f.xref], v);
    }
    for v in e.ancestors.iter().flatten() {
        add(&[f.ancestor], v);
    }
    d.add_text(f.stored_entity, serde_json::to_string(e)?);
    if e.parents.is_some() || e.children.is_some() {
        let hierarchy = Hierarchy {
            parents: e.parents.clone().unwrap_or_default(),
            children: e.children.clone().unwrap_or_default(),
        };
        d.add_text(f.stored_hierarchy, serde_json::to_string(&hierarchy)?);
    }
    Ok(d)
}
