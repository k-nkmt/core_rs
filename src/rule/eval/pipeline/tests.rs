use super::*;
use crate::rule::ir::{ComparisonLeaf, ComparisonOperand, NameRef, TypedCheck};
use arrow_array::{
    Array, ArrayRef, Decimal128Array, Float32Array, Float64Array, Int32Array, Int64Array,
    StringArray,
};
use arrow_schema::{Field, Schema};

// SYNTH-PIPE-001: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_DISTINCT_UNIQUENESS: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: VISITNUM
      operator: is_contained_by
      value: $tv_visitnum
    - name: VISITNUM
      operator: is_not_unique_set
      value: USUBJID
Core:
  Id: SYNTH-PIPE-001
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising distinct-value composition with a uniqueness leaf.
Executability: Fully Executable
Operations:
  - domain: TV
    id: $tv_visitnum
    name: VISITNUM
    operator: distinct
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - VISITNUM
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - SV
  Use Case: INDH
Sensitivity: Record
"#;

// SYNTH-PIPE-002: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_CHILD_LINK: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: MIDSTYPE
      operator: is_contained_by
      value: $tm_midstype
    - name: TMRPT
      operator: equal_to
      value: N
      value_is_literal: true
    - name: MIDSTYPE
      operator: is_not_unique_set
      value: USUBJID
Core:
  Id: SYNTH-PIPE-002
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising parent-to-child record link with rebased uniqueness.
Executability: Fully Executable
Match Datasets:
  - Name: TM
    Keys:
      - MIDSTYPE
Operations:
  - domain: TM
    id: $tm_midstype
    name: MIDSTYPE
    operator: distinct
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - MIDSTYPE
    - TMRPT
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - SPECIAL PURPOSE
  Domains:
    Include:
      - SM
Sensitivity: Record
"#;

// SYNTH-PIPE-003: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_GROUPED_MIN_DATE: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: USUBJID
      operator: is_contained_by
      value: $ex_usubjid
    - name: RFXSTDTC
      operator: date_not_equal_to
      value: $min_ex_exstdtc
Core:
  Id: SYNTH-PIPE-003
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising grouped minimum-date projection across datasets.
Executability: Fully Executable
Operations:
  - domain: EX
    id: $ex_usubjid
    name: USUBJID
    operator: distinct
  - domain: EX
    group:
      - USUBJID
    id: $min_ex_exstdtc
    name: EXSTDTC
    operator: min_date
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - RFXSTDTC
    - $min_ex_exstdtc
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - SPECIAL PURPOSE
  Domains:
    Include:
      - DM
  Use Case: INDH
Sensitivity: Record
"#;

// SYNTH-PIPE-004: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_DEFINE_ORIGIN: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check: 
  all:
    - name: variable_name
      operator: equal_to
      value: DVTERM
      value_is_literal: true
    - name: define_variable_origin_type
      operator: equal_to
      value: Derived
      value_is_literal: true
Core:
  Id: SYNTH-PIPE-004
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising define.xml origin metadata rule.
Executability: Fully Executable
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - variable_name
    - define_variable_origin_type
Rule Type: Variable Metadata Check against Define XML
Scope:
  Classes:
    Include:
      - EVENTS
  Domains:
    Include:
      - DV
Sensitivity: Dataset
"#;

// SYNTH-PIPE-005: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_REQUIRED_EMPTY: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: variable_name
      operator: is_contained_by
      value: $required_variables
    - name: variable_value
      operator: empty
Core:
  Id: SYNTH-PIPE-005
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising required-variable emptiness rule.
Executability: Fully Executable
Operations:
  - id: $required_variables
    operator: required_variables
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - variable_name
    - variable_value
Rule Type: Value Check with Dataset Metadata
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - ALL
  Use Case: INDH, PROD, NONCLIN
Sensitivity: Record
"#;

// SYNTH-PIPE-006: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_NAME_LENGTH: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: dataset_name
      operator: longer_than
      value: 8
Core:
  Id: SYNTH-PIPE-006
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising dataset metadata name-length rule.
Executability: Fully Executable
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - dataset_name
Rule Type: Dataset Metadata Check
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - SUPP--
    include_split_datasets: true
  Use Case: INDH, PROD
Sensitivity: Dataset
"#;

// SYNTH-PIPE-007: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_RELATIONSHIP_DISTINCT: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: VISITNUM
      operator: is_contained_by
      value: $tv_visitnum
    - name: VISIT
      operator: is_not_unique_relationship
      value: VISITNUM
Core:
  Id: SYNTH-PIPE-007
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising distinct-value composition with a relationship leaf.
Executability: Fully Executable
Operations:
  - domain: TV
    id: $tv_visitnum
    name: VISITNUM
    operator: distinct
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - VISITNUM
    - VISIT
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - ALL
  Use Case: INDH
Sensitivity: Record
"#;

// SYNTH-PIPE-008: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_DATE_EXTREMA_ROWS: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: DSDECOD
      operator: present_on_multiple_rows_within
      within: USUBJID
    - name: DSDECOD
      operator: equal_to
      value: INFORMED CONSENT OBTAINED
      value_is_literal: true
    - name: $min_ds_dsstdtc
      operator: date_not_equal_to
      value: RFICDTC
    - name: $min_ds_dsstdtc
      operator: date_equal_to
      value: DSSTDTC
Core:
  Id: SYNTH-PIPE-008
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising grouped date extrema composition over rows.
Executability: Fully Executable
Match Datasets:
  - Keys:
      - USUBJID
    Name: DM
Operations:
  - domain: DS
    group:
      - USUBJID
    id: $min_ds_dsstdtc
    name: DSSTDTC
    operator: min_date
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - DSDECOD
    - RFICDTC
    - DSSTDTC
    - $min_ds_dsstdtc
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - EVENTS
  Domains:
    Include:
      - DS
  Use Case: INDH
Sensitivity: Record
"#;

// SYNTH-PIPE-009: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_DATE_COMPARISON: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: DSTERM
      operator: contains
      value: INFORMED CONSENT
      value_is_literal: true
    - any:
        - all:
            - name: $min_ds_dsstdtc
              operator: date_equal_to
              value: DSSTDTC
            - any:
                - name: RFICDTC
                  operator: date_not_equal_to
                  value: $min_ds_dsstdtc
                - name: RFICDTC
                  operator: empty
        - all:
            - name: DSSTDTC
              operator: empty
            - name: RFICDTC
              operator: non_empty
            - name: $min_consent_dsstdtc
              operator: empty
Core:
  Id: SYNTH-PIPE-009
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising grouped date extrema date comparison.
Executability: Fully Executable
Match Datasets:
  - Keys:
      - USUBJID
    Name: DM
Operations:
  - domain: DS
    group:
      - USUBJID
    id: $min_ds_dsstdtc
    name: DSSTDTC
    operator: min_date
  - domain: DS
    filter:
      DSDECOD: INFORMED CONSENT OBTAINED
    group:
      - USUBJID
    id: $min_consent_dsstdtc
    name: DSSTDTC
    operator: min_date
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - DSTERM
    - RFICDTC
    - DSSTDTC
    - $min_ds_dsstdtc
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - EVENTS
  Domains:
    Include:
      - DS
  Use Case: INDH
Sensitivity: Record
"#;

// SYNTH-PIPE-010: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_DOMAIN_METADATA: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: $domain_is_custom
      operator: equal_to
      value: true
    - name: variable_name
      operator: is_not_contained_by
      value:
        - STUDYID
        - DOMAIN
        - USUBJID
        - POOLID
        - SPDEVID
        - VISIT
        - VISITNUM
        - VISITDY
        - ELEMENT
        - TAETORD
        - EPOCH
        - NHOID
        - FOCID
        - SPTOBID
        - STOCONID
        - IGDCMPID
        - MIDS
        - RELMIDS
        - MIDSDTC
        - RSUBJID
        - RDEVID
        - SREL
        - APID
      value_is_literal: true
    - name: variable_name
      operator: prefix_is_not_contained_by
      prefix: 2
      value: $domain_list
Core:
  Id: SYNTH-PIPE-010
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising raw domain binding to variable metadata.
Executability: Fully Executable
Operations:
  - id: $domain_list
    name: DOMAIN
    operator: distinct
  - id: $domain_is_custom
    operator: domain_is_custom
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - $domain_list
    - variable_name
Rule Type: Variable Metadata Check
Scope:
  Classes:
    Include:
      - FINDINGS
      - INTERVENTIONS
      - EVENTS
  Domains:
    Include:
      - ALL
  Use Case: INDH, PROD
Sensitivity: Record
"#;

// SYNTH-PIPE-011: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_DATASET_NAMES: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: dataset_name
      operator: matches_regex_case_insensitive
      value: ^FA[A-Za-z0-9]{1,2}$
    - name: dataset_name
      operator: suffix_is_not_contained_by_case_insensitive
      suffix: 2
      value: $list_dataset_names
Core:
  Id: SYNTH-PIPE-011
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising dataset-names affix membership rule.
Executability: Fully Executable
Operations:
  - id: $list_dataset_names
    operator: dataset_names
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - dataset_name
    - $list_dataset_names
Rule Type: Dataset Metadata Check
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - ALL
    include_split_datasets: true
  Use Case: INDH
Sensitivity: Dataset
"#;

// SYNTH-PIPE-012: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_MATCHED_DY: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: --STDTC
      operator: is_complete_date
    - name: RFSTDTC
      operator: is_complete_date
    - name: --STDY
      operator: not_equal_to
      value: $val_stdy
Core:
  Id: SYNTH-PIPE-012
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising matched study-day date rule.
Executability: Fully Executable
Match Datasets:
  - Keys:
      - USUBJID
    Name: DM
Operations:
  - id: $val_stdy
    name: --STDTC
    operator: dy
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - --STDY
    - --STDTC
    - $val_stdy
    - RFSTDTC
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Exclude:
      - DM
  Use Case: INDH
Sensitivity: Record
"#;

// SYNTH-PIPE-013: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_RECORD_COUNT: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: $records_in_dataset
      operator: equal_to
      value: 0
Core:
  Id: SYNTH-PIPE-013
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising filtered record-count rule.
Executability: Fully Executable
Operations:
  - id: $records_in_dataset
    operator: record_count
Outcome:
  Message: Synthetic fixture rule violation.
Rule Type: Dataset Metadata Check
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - ALL
Sensitivity: Dataset
"#;

// SYNTH-PIPE-014: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_GUARDED_COLUMNS: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  any:
    - any:
        - name: STUDYID
          operator: not_exists
        - name: --SEQ
          operator: not_exists
        - name: DOMAIN
          operator: not_exists
    - all:
        - name: USUBJID
          operator: not_exists
        - name: POOLID
          operator: not_exists
Core:
  Id: SYNTH-PIPE-014
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising guarded missing-column membership rule.
Executability: Partially Executable - Possible Underreporting
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - STUDYID
    - DOMAIN
    - USUBJID
    - POOLID
    - --SEQ
Rule Type: Record Data
Scope:
  Classes:
    Include:
      # Correction 2025-04-15: limit to 3 observational classes 
      # This prevents requiring e.g. DMSEQ, RELREC and SUPPxx datasets
      - INTERVENTIONS
      - EVENTS
      - FINDINGS
  Domains:
    Include:
      - ALL
Sensitivity: Dataset
"#;

// SYNTH-PIPE-015: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_DEFINE_ITEM_SCOPE: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - any:
      - name: define_variable_name
        operator: equal_to
        value: ETHNIC
        value_is_literal: true
      - name: define_variable_name
        operator: equal_to
        value: CETHNIC
        value_is_literal: true
    - any:
      - name: define_variable_codelist_coded_values
        operator: not_matches_regex
        value: (^|,)HISPANIC OR LATINO(,|$)
      - name: define_variable_codelist_coded_values
        operator: not_matches_regex
        value: (^|,)NOT HISPANIC OR LATINO(,|$)
Core:
  Id: SYNTH-PIPE-015
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising define.xml item codelist scope rule.
Executability: Fully Executable
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - define_variable_name
    - define_variable_codelist_coded_values
Rule Type: Define Item Metadata Check
Scope:
  Classes:
    Include:
      - SPECIAL PURPOSE
      - RELATIONSHIP
  Domains:
    Include:
      - DM
      - SUPPDM
Sensitivity: Record
"#;

// SYNTH-PIPE-016: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_FILTERED_COUNT: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: $trt_count
      operator: equal_to
      value: 1
    - name: $randqt_count
      operator: less_than
      value: 1
Core:
  Id: SYNTH-PIPE-016
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising filtered grouped-count comparison rule.
Executability: Fully Executable
Operations:
  - filter:
      TSPARMCD: TRT
    id: $trt_count
    name: TSPARMCD
    operator: record_count
  - filter:
      TSPARMCD: RANDQT
    id: $randqt_count
    name: TSPARMCD
    operator: record_count
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - $trt_count
    - $randqt_count
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - TRIAL DESIGN
  Domains:
    Include:
      - TS
Sensitivity: Dataset
"#;

// SYNTH-PIPE-017: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_DATASET_SIZE: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: $dataset_size
      operator: greater_than
      value: 5368709120
      value_is_literal: true
Core:
  Id: SYNTH-PIPE-017
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising dataset-size scalar rule.
Executability: Fully Executable
Operations:
  - id: $dataset_size
    name: dataset_size
    operator: extract_metadata
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - $dataset_size
Rule Type: Dataset Metadata Check
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - ALL
Sensitivity: Dataset
"#;

// SYNTH-PIPE-018: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_WHITESPACE: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: variable_data_type
      operator: equal_to
      value: Char
      value_is_literal: true
    - name: variable_value
      operator: matches_regex
      value: ^\s
Core:
  Id: SYNTH-PIPE-018
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising leading-whitespace cell rule.
Executability: Fully Executable
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - variable_value
    - variable_name
Rule Type: Value Check with Variable Metadata
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - ALL
Sensitivity: Record
"#;

// SYNTH-PIPE-019: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_RELREC: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: PPCAT
      operator: non_empty
    - name: RELREC.PCRFTDTC
      operator: non_empty
    - name: PPRFTDTC
      operator: equal_to
      value: RELREC.PCRFTDTC
    - name: PPCAT
      operator: not_equal_to
      value: RELREC.PCTEST
Core:
  Id: SYNTH-PIPE-019
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising relrec relationship membership rule.
Executability: Partially Executable - Possible Underreporting
Match Datasets:
  - Name: RELREC
    Wildcard: PC
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - PPCAT
    - PPRFTDTC
    - RELREC.PCRFTDTC
    - RELREC.PCTEST
Sensitivity: Record
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - FINDINGS
  Domains:
    Include:
      - PP
"#;

// SYNTH-PIPE-020: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_LIBRARY_CODELIST: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: $domain_is_custom
      operator: equal_to
      value: false
    - name: define_variable_ccode
      operator: equal_to
      value: C66734
      value_is_literal: true
    - name: define_variable_codelist_coded_codes
      operator: is_not_contained_by
      value: $domain_lib_ccode
Core:
  Id: SYNTH-PIPE-020
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising define-item library codelist membership rule.
Executability: Fully Executable
Operations:
  - id: $domain_is_custom
    operator: domain_is_custom
  - ct_attribute: Term CCODE
    id: $domain_lib_ccode
    operator: get_codelist_attributes
    name: DOMAIN
    ct_conditions:
      - Codelist Code: C66734
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - define_variable_codelist_coded_codes
Rule Type: Define Item Metadata Check against Library Metadata
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - ALL
  Use Case: INDH, PROD, NONCLIN
Sensitivity: Record
"#;

// SYNTH-PIPE-021: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_JOINED_COUNT: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: DTHFL
      operator: equal_to
      value: 'Y'
      value_is_literal: true
    - name: $ae_fatal_death_count
      operator: equal_to
      value: 0
Core:
  Status: Draft
  Version: '1'
  Id: SYNTH-PIPE-021
Description: Synthetic fixture rule exercising joined grouped-count rule.
Executability: Fully Executable
Grouping_Variables:
  - USUBJID
Match Datasets:
  - Keys:
      - USUBJID
    Name: DM
Operations:
  - domain: AE
    filter:
      AEOUT: FATAL
      AESDTH: 'Y'
    group:
      - USUBJID
    id: $ae_fatal_death_count
    name: AEOUT
    operator: record_count
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - $ae_fatal_death_count
    - DTHFL
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - EVENTS
  Domains:
    Include:
      - AE
Sensitivity: Group
"#;

// SYNTH-PIPE-022: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_ITEMREF_ORDER: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: define_variable_name
      operator: non_empty
    - name: define_variable_role
      operator: non_empty
    - name: define_variable_role
      operator: not_equal_to
      value: library_variable_role
Core:
  Id: SYNTH-PIPE-022
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising define-item library role join rule.
Executability: Fully Executable
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - define_variable_role
    - define_variable_name
    - library_variable_role
Rule Type: Define Item Metadata Check against Library Metadata
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - ALL
Sensitivity: Record
"#;

// SYNTH-PIPE-023: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_DTYPE_JOIN: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: variable_data_type
      operator: not_equal_to
      value: library_variable_data_type
Core:
  Id: SYNTH-PIPE-023
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising library datatype join rule.
Executability: Partially Executable - Possible Overreporting
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - variable_name
    - variable_data_type
    - library_variable_data_type
Rule Type: Variable Metadata Check against Library Metadata
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - ALL
Sensitivity: Record
"#;

// SYNTH-PIPE-024: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_COLLECTED_DUR: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: variable_name
      operator: suffix_equal_to
      suffix: 3
      value: DUR
      value_is_literal: true
    - name: variable_value
      operator: non_empty
    - name: $dur_collected
      operator: equal_to
      value: "False"
      value_is_literal: true
Core:
  Id: SYNTH-PIPE-024
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising collected duration-variable rule.
Executability: Fully Executable
Operations:
  - id: $dur_collected
    name: --DUR
    operator: define_variable_metadata
    attribute_name: 'define_variable_is_collected'
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - variable_name
    - variable_value
    - define_variable_is_collected
Rule Type: Value Check against Define XML Variable
Scope:
  Classes:
    Exclude:
      - TRIAL DESIGN
  Domains:
    Include:
      - ALL
Sensitivity: Record
"#;

// SYNTH-PIPE-025: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_DEFINE_CONTENTS: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: $domain_is_custom
      operator: equal_to
      value: true
    - name: define_dataset_class
      operator: equal_to
      value: FINDINGS
      value_is_literal: true
    - name: --TESTCD
      operator: not_exists
Core:
  Id: SYNTH-PIPE-025
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising define contents dataset-presence rule.
Executability: Fully Executable
Operations:
  - id: $domain_is_custom
    operator: domain_is_custom
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - domain
    - --TESTCD
    - define_dataset_class
Rule Type: Dataset Contents Check against Define XML
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - ALL
Sensitivity: Dataset
"#;

// SYNTH-PIPE-026: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_DEFINE_PATTERNS: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: $domain_is_custom
      operator: equal_to
      value: true
    - name: define_dataset_class
      operator: equal_to
      value: INTERVENTIONS
      value_is_literal: true
    - name: --TRT
      operator: not_exists
Core:
  Id: SYNTH-PIPE-026
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising define contents dataset-pattern rule.
Executability: Fully Executable
Operations:
  - id: $domain_is_custom
    operator: domain_is_custom
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - domain
    - --TRT
    - define_dataset_class
Rule Type: Dataset Contents Check against Define XML
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - ALL
Sensitivity: Dataset
"#;

// SYNTH-PIPE-027: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_THREE_WAY: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: define_variable_name
      operator: non_empty
    - name: library_variable_core
      operator: equal_to
      value: Perm
      value_is_literal: true
    - name: define_variable_has_no_data
      operator: empty
    - any:
        - name: variable_name
          operator: empty
        - name: variable_is_empty
          operator: equal_to
          value: true
Core:
  Id: SYNTH-PIPE-027
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising three-way missing-variable union rule.
Executability: Fully Executable
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - define_variable_name
    - define_variable_has_no_data
    - library_variable_core
    - variable_name
    - variable_is_empty
Rule Type: Variable Metadata Check against Define XML and Library Metadata
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - ALL
Sensitivity: Record
"#;

// SYNTH-PIPE-028: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_RECORD_KEY: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: define_key_sequence_is_unique
      operator: equal_to
      value: false
Core:
  Id: SYNTH-PIPE-028
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising define contents record-key uniqueness rule.
Executability: Fully Executable
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - define_dataset_key_sequence
    - define_key_sequence_is_unique
Rule Type: Dataset Contents Check against Define XML
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - ALL
Sensitivity: Record
"#;

// SYNTH-PIPE-029: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_SORTEDNESS: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: TMRPT
      operator: equal_to
      value: Y
      value_is_literal: true
    - name: SMSTDTC
      operator: exists
    - name: SMSTDTC
      operator: non_empty
    - any:
      - name: MIDS
        operator: not_matches_regex
        value: .*?(\d+$)
      - name: MIDS
        operator: target_is_not_sorted_by
        regex: .*?(\d+$)
        strict_incremental_ordering: true
        value:
          - name: SMSTDTC
            null_position: first
            sort_order: asc
        within: 
          - USUBJID
          - MIDSTYPE
Core:
  Id: SYNTH-PIPE-029
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising sortedness rebasing rule.
Executability: Fully Executable
Match Datasets:
  - Keys:
      - MIDSTYPE
    Name: TM
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - MIDS
    - MIDSTYPE
    - TMRPT
    - SMSTDTC
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - SM
Sensitivity: Record
"#;

// SYNTH-PIPE-030: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_BASIC_MATCH: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: --ENDTC
      operator: non_empty
    - any:
      - name: --ENDTC
        operator: date_less_than
        value: RFXSTDTC
      - name: --ENDTC
        operator: date_greater_than
        value: RFXENDTC
Core:
  Id: SYNTH-PIPE-030
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising basic match comparison rule.
Executability: Fully Executable
Match Datasets:
  - Keys:
      - USUBJID
    Name: DM
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - --ENDTC 
    - RFXSTDTC
    - RFXENDTC
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - INTERVENTIONS
  Domains:
    Include:
      - EC
      - EX
Sensitivity: Record
"#;

// SYNTH-PIPE-031: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_SUPP_LINK: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: AETERM
      operator: non_empty
    - any:
      - name: AETRTEM
        operator: not_exists
      - name: AETRTEM  
        operator: empty
Core:
  Id: SYNTH-PIPE-031
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising supp-- qualifier linking rule.
Executability: Fully Executable
Match Datasets:
  - Keys:
      - USUBJID
    Name: SUPPAE
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - AETERM
    - AESTDTC
    - AETRTEM
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - EVENTS
  Domains:
    Include:
      - AE
Sensitivity: Record
"#;

// SYNTH-PIPE-032: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_TS_VERSION: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: TSPARMCD
      operator: equal_to
      value: SSTDTC
      value_is_literal: true
    - name: TSVAL
      operator: is_not_latest_available_external_dictionary_version
      external_dictionary_type: meddra
      version: $define_meddra_version
Core:
  Id: SYNTH-PIPE-032
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising ts version applicability rule.
Executability: Fully Executable
Match Datasets:
  - Keys:
      - STUDYID
    Name: TS
Operations:
  - id: $define_meddra_version
    operator: get_define_external_dictionary_version
    external_dictionary_type: meddra
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - STUDYID
    - TSPARMCD
    - TSVAL
    - $define_meddra_version
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - EVENTS
  Domains:
    Include:
      - AE
Sensitivity: Dataset
"#;

// SYNTH-PIPE-033: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_DUR_ISO: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: $STYPE_INTERVENTIONAL
      operator: greater_than_or_equal_to
      value: 1
    - name: $TS_TSPARMCD_VALUES
      operator: does_not_contain
      value: PCLAS
      value_is_literal: true
Core:
  Id: SYNTH-PIPE-033
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising iso-8601 duration format rule.
Executability: Fully Executable
Operations:
  - filter:
      TSPARMCD: STYPE
      TSVAL: INTERVENTIONAL
    id: $STYPE_INTERVENTIONAL
    operator: record_count
  - filter:
      TSPARMCD: PCLAS
    id: $TSPARMCD_PCLAS
    operator: record_count
  - domain: TS
    id: $TS_TSPARMCD_VALUES
    name: TSPARMCD
    operator: distinct
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - $STYPE_INTERVENTIONAL
    - $TSPARMCD_PCLAS
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - TRIAL DESIGN
  Domains:
    Include:
      - TS
Sensitivity: Dataset
"#;

// SYNTH-PIPE-034: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_DATE_ISO: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: $STYPE_INTERVENTIONAL
      operator: greater_than_or_equal_to
      value: 1
    - name: $TS_TSPARMCD_VALUES
      operator: does_not_contain
      value: TRT
      value_is_literal: true
Core:
  Id: SYNTH-PIPE-034
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising iso-8601 date format rule.
Executability: Fully Executable
Operations:
  - filter:
      TSPARMCD: STYPE
      TSVAL: INTERVENTIONAL
    id: $STYPE_INTERVENTIONAL
    operator: record_count
  - filter:
      TSPARMCD: TRT
    id: $TSPARMCD_TRT
    operator: record_count
  - domain: TS
    id: $TS_TSPARMCD_VALUES
    name: TSPARMCD
    operator: distinct
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - $STYPE_INTERVENTIONAL
    - $TSPARMCD_TRT
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - TRIAL DESIGN
  Domains:
    Include:
      - TS
Sensitivity: Dataset
"#;

// SYNTH-PIPE-035: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_GROUPED_MEMBERSHIP: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: $ts_tsparmcd
      operator: does_not_contain
      value: SSTDTC
      value_is_literal: true
Core:
  Id: SYNTH-PIPE-035
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising grouped membership presence rule.
Executability: Fully Executable
Operations:
  - domain: TS
    group:
      - STUDYID
    id: $ts_tsparmcd
    name: TSPARMCD
    operator: distinct
  - filter:
      TSPARMCD: SSTDTC
    id: $tsparmcd_sstdtc_count
    operator: record_count
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - $tsparmcd_sstdtc_count
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - TRIAL DESIGN
  Domains:
    Include:
      - TS
Sensitivity: Dataset
"#;

// SYNTH-PIPE-036: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_COLLECTED_JOIN: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: define_variable_name
      operator: non_empty
    - name: library_variable_core
      operator: equal_to
      value: Perm
      value_is_literal: true
    - name: define_variable_is_collected
      operator: equal_to
      value: true
    - name: variable_name
      operator: empty
Core:
  Id: SYNTH-PIPE-036
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising collected-variable join rule.
Executability: Fully Executable
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - define_variable_name
    - library_variable_core
    - define_variable_is_collected
    - variable_name
Rule Type: Variable Metadata Check against Define XML and Library Metadata
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - ALL
Sensitivity: Record
"#;

// SYNTH-PIPE-037: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_CT_MEMBERSHIP: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: library_variable_ccode_values
      operator: non_empty
    - name: library_variable_ccode
      operator: is_contained_by
      value: $non_extensible_codelist_codes
    - name: variable_value
      operator: non_empty
    - name: variable_value
      operator: is_not_substring_of
      value: library_variable_ccode_values
Core:
  Id: SYNTH-PIPE-037
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising codelist membership rule.
Executability: Fully Executable
Operations:
  - id: $non_extensible_codelist_codes
    name: $non_extensible_codelist_codes
    operator: get_codelist_attributes
    ct_attribute: Codelist Code
    ct_conditions:
      - Extensible: 'No'
      - Standard Type: 'sdtm'
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - variable_name
    - variable_value
    - library_variable_ccode
    - library_variable_codelist_value
Rule Type: Value Check against Library Metadata
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - ALL
Sensitivity: Record
"#;

// SYNTH-PIPE-038: synthetic replacement for the pipeline invariant tests.
const SYNTH_PIPE_DEFINE_METADATA_GATE: &str = r#"
Authorities:
  - Organization: Synthetic
    Standards:
      - Name: SDTMIG
        Version: '3.4'
Check:
  all:
    - name: $rscat_ccode
      operator: equal_to
      value: C118971
      value_is_literal: true
    - name: RSEVAL
      operator: exists
Core:
  Id: SYNTH-PIPE-038
  Status: Draft
  Version: '1'
Description: Synthetic fixture rule exercising define metadata gated schema rule.
Executability: Fully Executable
Operations:
  - id: $rscat_ccode
    name: RSCAT
    operator: define_variable_metadata
    attribute_name: define_variable_ccode
Outcome:
  Message: Synthetic fixture rule violation.
  Output Variables:
    - RSEVAL
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - FINDINGS
  Domains:
    Include:
      - RS
Sensitivity: Dataset
"#;

fn text_column(rows: Vec<Option<&str>>) -> ArrayRef {
    Arc::new(StringArray::from(rows)) as ArrayRef
}

const GROUPED_DATE_RULE_YAML: &str = r#"
Authorities:
  - Organization: CDISC
    Standards:
      - Name: SDTMIG
        References:
          - Citations:
              - Cited Guidance: example
                Document: IG v3.4
                Item: Specification
                Section: '5.2'
            Origin: SDTM and SDTMIG Conformance Rules
            Rule Identifier:
              Id: CG0147
              Version: '1'
            Version: '2.0'
        Version: '3.4'
Check:
  all:
    - name: USUBJID
      operator: is_contained_by
      value: $ex_usubjid
    - any:
        - all:
            - name: RFXENDTC
              operator: non_empty
            - any:
                - name: RFXENDTC
                  operator: date_not_equal_to
                  value: $max_ex_exstdtc
                - name: $max_ex_exstdtc
                  operator: empty
            - any:
                - name: RFXENDTC
                  operator: date_not_equal_to
                  value: $max_ex_exendtc
                - name: $max_ex_exendtc
                  operator: empty
        - all:
            - name: RFXENDTC
              operator: empty
            - any:
                - name: $max_ex_exstdtc
                  operator: non_empty
                - name: $max_ex_exendtc
                  operator: non_empty
        - name: RFXENDTC
          operator: date_less_than
          value: $max_ex_exendtc
        - name: RFXENDTC
          operator: date_less_than
          value: $max_ex_exstdtc
Core:
  Id: CORE-999900
  Status: Published
  Version: '1'
Description: Raise an error when EX records are present for subject, but
  RFXENDTC in the DM dataset does not equal the latest value of
  EXSTDTC or EXENDTC in the EX dataset.
Executability: Fully Executable
Operations:
  - domain: EX
    id: $ex_usubjid
    name: USUBJID
    operator: distinct
  - domain: EX
    group:
      - USUBJID
    id: $max_ex_exstdtc
    name: EXSTDTC
    operator: max_date
  - domain: EX
    group:
      - USUBJID
    id: $max_ex_exendtc
    name: EXENDTC
    operator: max_date
Outcome:
  Message: RFXENDTC does not equal the latest value of EXSTDTC or EXENDTC
    in the EX dataset.
  Output Variables:
    - RFXENDTC
    - $max_ex_exstdtc
    - $max_ex_exendtc
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - SPECIAL PURPOSE
  Domains:
    Include:
      - DM
  Use Case: INDH
Sensitivity: Record
"#;

fn parse_rule(yaml: &str) -> crate::rule::ir::TypedRule {
    let load = crate::rule::yaml::parse_typed_rule(yaml).unwrap_or_else(|reject| {
        panic!(
            "fixture parses: {} at {:?}",
            reject.reason.message, reject.reason.path
        )
    });
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
    load.rule
}

fn assert_definition_diagnostic(yaml: &str, code: &str, path: &str) {
    match crate::rule::yaml::parse_typed_rule(yaml) {
        Ok(load) => assert!(
            load.diagnostics.iter().any(|diagnostic| {
                diagnostic.code == code && diagnostic.path == path && diagnostic.position.is_some()
            }),
            "expected {code} at {path}: {:?}",
            load.diagnostics
        ),
        Err(rejection) => {
            assert_eq!(
                if rejection.unsupported {
                    "unsupported_definition"
                } else {
                    "invalid_definition"
                },
                code
            );
            assert_eq!(rejection.reason.path.as_deref(), Some(path));
            assert!(rejection.reason.position.is_some());
        }
    }
}

#[test]
fn study_sensitivity_does_not_load_through_target_driver() {
    let rule = parse_rule(include_str!(
        "../../../../tests/fixtures/composed/trial_design_presence.yaml"
    ));
    let entries = [crate::DatasetEntry::new("target").with_domain("TS")];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let reports = evaluate_scoped_targets(
        &rule,
        &inventory,
        &crate::ReferenceData::new(),
        &Budget::default(),
        |_| -> Result<Option<Vec<RecordBatch>>, std::convert::Infallible> {
            panic!("the target driver cannot evaluate Study reports")
        },
    )
    .unwrap();
    let [report] = reports.as_slice() else {
        panic!("one target report expected")
    };
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "unsupported");
    assert_eq!(diagnostic.path.as_deref(), Some("Sensitivity"));
}

#[test]
fn t07_review_dataset_scalar_loads_only_required_tables() {
    let yaml = "Core:\n  Id: REVIEW\n  Version: '1'\n  Status: Draft\n\
            Description: test\nExecutability: Fully Executable\n\
            Authorities:\n  - Organization: CDISC\n\
            Rule Type: Record Data\nSensitivity: Dataset\n\
            Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
            Outcome:\n  Message: test\n  Output Variables: [$countries]\n\
            Check:\n  all:\n    - name: $countries\n      operator: non_empty\n\
            Operations:\n  - id: $countries\n    operator: get_countries\n    attribute_name: alpha_3\n";
    let entries = [crate::DatasetEntry::new("target").with_domain("DM")];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let evaluate = |yaml: &str| {
        let mut loads = Vec::new();
        let reports = evaluate_scoped_targets(
            &parse_rule(yaml),
            &inventory,
            &crate::ReferenceData::new(),
            &Budget::default(),
            |id| {
                loads.push(id.to_string());
                Ok::<_, std::convert::Infallible>(None)
            },
        )
        .unwrap();
        (reports, loads)
    };
    let (reports, loads) = evaluate(yaml);
    assert!(loads.is_empty(), "unexpected loads: {loads:?}");
    let report = &reports[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(CheckOutcome::Fail));
    let finding = report.dataset_finding().unwrap();
    assert!(finding.failing_rows().is_empty());
    assert_eq!(finding.scalar_values()[0].name(), "$countries");
    let crate::OutputValue::StringList(countries) = finding.scalar_values()[0].value() else {
        panic!("expected the countries list");
    };
    assert!(countries.values().iter().any(|code| code == "USA"));
    for requires_target in [
        yaml.replace("[$countries]", "[USUBJID]"),
        yaml.replace(
            "operator: non_empty",
            "operator: non_empty\n    - name: USUBJID\n      operator: exists",
        ),
        format!("{yaml}  - id: $rows\n    operator: record_count\n"),
    ] {
        let (reports, loads) = evaluate(&requires_target);
        assert_eq!(loads, ["target"]);
        assert_eq!(reports[0].diagnostic().unwrap().code, "missing_input");
    }
}

#[test]
fn t07_review_invalid_dictionary_version_reports_reference_diagnostic() {
    let yaml = "Core:\n  Id: REVIEWVER\n  Version: '1'\n  Status: Draft\n\
            Description: test\nExecutability: Fully Executable\n\
            Authorities:\n  - Organization: CDISC\n\
            Rule Type: Record Data\nSensitivity: Dataset\n\
            Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
            Outcome:\n  Message: test\n\
            Check:\n  all:\n    - name: $define\n      operator: greater_than\n      value: $distribution\n\
            Operations:\n  - id: $define\n    operator: get_define_external_dictionary_version\n    external_dictionary_type: loinc\n  - id: $distribution\n    operator: get_external_dictionary_version\n    external_dictionary_type: loinc\n";
    let budget = Budget::default();
    let define = crate::DefineMetadata::from_xml(
            r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1"><Study OID="S"><MetaDataVersion OID="M" def:DefineVersion="2.1.0"><ItemGroupDef OID="IG.LB" Name="LB"/><CodeList OID="C"><ExternalCodeList Dictionary="LOINC" Version="NaN"/></CodeList></MetaDataVersion></Study></ODM>"#,
            None,
            None,
            &budget,
        )
        .unwrap();
    let dictionary = crate::ExternalDictionary::from_files(
            crate::ExternalDictionaryType::Loinc,
            [(
                "Loinc.csv",
                "LOINC_NUM,COMPONENT,STATUS,VersionLastChanged\n\"100-1\",\"ACTIVE OLD\",\"ACTIVE\",\"2.9\"\n",
            )],
            Some("2.82"),
            &budget,
        )
        .unwrap();
    let references = crate::ReferenceData::new()
        .with_define(Arc::new(define))
        .with_external_dictionary(Arc::new(dictionary))
        .unwrap();
    let batch = RecordBatch::new_empty(Arc::new(Schema::empty()));
    let target = crate::DatasetEntry::new("lb.xpt").with_domain("LB");
    let report = evaluate_target(
        &parse_rule(yaml),
        &[batch],
        &target,
        &HashMap::new(),
        &[target],
        &references,
        &budget,
    );
    assert_eq!(report.status(), ExecutionStatus::Error);
    let diagnostic = report.diagnostic().unwrap();
    assert_eq!(diagnostic.code, "invalid_version");
    assert_eq!(diagnostic.path.as_deref(), Some("Check"));
    assert_eq!(
        diagnostic.message,
        "dictionary version operand \"NaN\" is not a finite number"
    );
}

#[test]
fn code_built_shared_checks_keep_their_dag_through_typed_evaluation() {
    let scalar = arrow_array::Scalar::new(int64_column(vec![Some(1)]));
    let mut node = crate::Plan::equal_to(
        crate::Column::Name("SEQ".to_string()),
        crate::Operand::Scalar(scalar),
    );
    for depth in 0..28 {
        node = if depth % 2 == 0 {
            crate::Plan::all([node.clone(), node])
        } else {
            crate::Plan::any([node.clone(), node])
        };
    }
    let typed = crate::Rule::record_data(node, "shared dag", Sensitivity::Record)
        .typed_rule()
        .expect("the shared code-built DAG converts");
    assert_eq!(crate::rule::ir::validate_typed_rule(&typed), vec![]);

    let schema = Arc::new(Schema::new(vec![Field::new("SEQ", DataType::Int64, true)]));
    let batches =
        vec![RecordBatch::try_new(schema, vec![int64_column(vec![Some(0), Some(1)])]).unwrap()];
    let entry = crate::DatasetEntry::new("dm").with_domain("DM");
    let report = evaluate_target(
        &typed,
        &batches,
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    assert_eq!(report.record_findings().len(), 1);
    assert_eq!(report.record_findings()[0].origin().global_row, 1);
}

#[test]
fn code_built_shared_domain_condition_keeps_its_dag_at_the_depth_boundary() {
    fn shared_domain_groups(depth: usize) -> crate::check::domain_presence::DomainCondition {
        let mut node = crate::check::domain_presence::DomainCondition::exists("DM");
        for _ in 0..depth {
            node = crate::check::domain_presence::DomainCondition::all([node.clone(), node]);
        }
        node
    }

    let typed = crate::Rule::domain_presence(shared_domain_groups(32), "shared dag")
        .typed_rule()
        .expect("32 Boolean levels remain valid");
    assert_eq!(crate::rule::ir::validate_typed_rule(&typed), vec![]);
    let entries = [crate::DatasetEntry::new("dm-id")
        .with_domain("DM")
        .with_file_name("dm.xpt")];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let submission = evaluate_submission(
        &typed,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |_| -> Result<Option<Vec<RecordBatch>>, std::convert::Infallible> {
            panic!("domain presence must not read table bodies")
        },
    )
    .unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Succeeded);
    assert_eq!(
        submission.reports()[0].outcome(),
        Some(crate::CheckOutcome::Fail)
    );

    let rejected = crate::Rule::domain_presence(shared_domain_groups(33), "shared dag")
        .typed_rule()
        .expect_err("33 Boolean levels reject");
    assert!(
        rejected
            .iter()
            .any(|diagnostic| diagnostic.message.contains("maximum Boolean depth"))
    );
}

const DOMAIN_PRESENCE_YAML: &str = r#"
Authorities:
  - Organization: CDISC
    Standards: []
Check:
  all:
    - name: MS
      operator: exists
    - name: MB
      operator: not_exists
Core:
  Id: CORE-999901
  Status: Published
  Version: '1'
Description: Raise an error when MS is present but MB is absent.
Executability: Fully Executable
Outcome:
  Message: MB must be present when MS is present.
  Output Variables:
    - MS
    - MB
Rule Type: Domain Presence Check
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - MS
Sensitivity: Dataset
"#;

const VARIABLE_EXISTS_PRESENCE_YAML: &str = r#"
Authorities:
  - Organization: CDISC
    Standards: []
Check:
  all:
    - name: $EXVAMTU_EXISTS
      operator: equal_to
      value: true
    - name: EC
      operator: exists
Operations:
  - domain: EX
    id: $EXVAMTU_EXISTS
    name: EXVAMTU
    operator: variable_exists
Core:
  Id: CORE-999906
  Status: Published
  Version: '1'
Description: Raise an error when EXVAMTU and EC are present.
Executability: Fully Executable
Outcome:
  Message: EXVAMTU must not be present when EC is present.
  Output Variables:
    - $EXVAMTU_EXISTS
Rule Type: Domain Presence Check
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include:
      - EX
Sensitivity: Dataset
"#;

#[test]
fn grouped_date_operands_and_outputs_end_to_end() {
    // DM rows: subject 01 matches the latest EX date (pass),
    // subject 02 predates it (fail), subject 03 has no EX rows
    // (pass — the containment guard fails the violation branch).
    let dm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("RFXENDTC", DataType::Utf8, true),
    ]));
    let dm = vec![
        RecordBatch::try_new(
            dm_schema,
            vec![
                text_column(vec![Some("01"), Some("02"), Some("03")]),
                text_column(vec![Some("2024-01-15"), Some("2024-01-10"), None]),
            ],
        )
        .unwrap(),
    ];
    let ex_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("EXSTDTC", DataType::Utf8, true),
        Field::new("EXENDTC", DataType::Utf8, true),
    ]));
    let ex = vec![
        RecordBatch::try_new(
            ex_schema,
            vec![
                text_column(vec![Some("01"), Some("02"), Some("02")]),
                text_column(vec![
                    Some("2024-01-01"),
                    Some("2024-01-05"),
                    Some("2024-01-08"),
                ]),
                text_column(vec![
                    Some("2024-01-15"),
                    Some("2024-01-15"),
                    Some("2024-01-12"),
                ]),
            ],
        )
        .unwrap(),
    ];
    let rule = parse_rule(GROUPED_DATE_RULE_YAML);
    let entry = crate::DatasetEntry::new("dm").with_domain("DM");
    let mut sources = HashMap::new();
    sources.insert("EX".to_string(), ex.as_slice());
    let report = evaluate_target(
        &rule,
        &dm,
        &entry,
        &sources,
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().row_in_batch, 1);
    let values = findings[0].values();
    assert_eq!(values.len(), 3);
    assert_eq!(values[0].name(), "RFXENDTC");
    assert_eq!(
        values[0].value(),
        &crate::OutputValue::Text("2024-01-10".to_string())
    );
    assert_eq!(values[1].name(), "$max_ex_exstdtc");
    assert_eq!(
        values[1].value(),
        &crate::OutputValue::Text("2024-01-08".to_string())
    );
    assert_eq!(values[2].name(), "$max_ex_exendtc");
    assert_eq!(
        values[2].value(),
        &crate::OutputValue::Text("2024-01-15".to_string())
    );
}

fn comparison_rule(
    output_variables: Vec<String>,
    operations: Vec<crate::rule::ir::TypedOperation>,
) -> TypedRule {
    TypedRule {
        metadata: crate::rule::RuleMetadata::default(),
        id: None,
        message: "message".to_string(),
        rule_type: crate::rule::ir::RuleTypeKind::RecordData,
        sensitivity: Sensitivity::Record,
        scope: crate::core::scope::ScopeSpec {
            classes: crate::core::scope::Selector::Any,
            ..crate::core::scope::ScopeSpec::unconstrained()
        },
        operations,
        check: TypedCheck::All(
            (vec![TypedCheck::Comparison(ComparisonLeaf {
                operator: crate::check::comparison::Operator::LessThan,
                name: NameRef::Column("AESEQ".to_string()),
                operand: ComparisonOperand::Integer(2),
                conversion: None,
            })])
            .into(),
        ),
        matches: Vec::new(),
        output_variables,
        grouping: Vec::new(),
    }
}

fn aeseq_batches(values: Vec<i64>) -> Vec<RecordBatch> {
    let schema = Arc::new(Schema::new(vec![Field::new(
        "AESEQ",
        DataType::Int64,
        true,
    )]));
    vec![
        RecordBatch::try_new(schema, vec![Arc::new(Int64Array::from(values)) as ArrayRef]).unwrap(),
    ]
}

#[test]
fn missing_output_column_projects_the_absent_column_sentinel() {
    // Rows 1 and 3 violate the leaf; the missing output column is
    // schema evidence and reports the shared sentinel on each row.
    let batches = aeseq_batches(vec![1, 5, 1]);
    let rule = comparison_rule(vec!["ABSENT".to_string()], Vec::new());
    let entry = crate::DatasetEntry::new("ae");
    let report = evaluate_target(
        &rule,
        &batches,
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    assert_eq!(report.record_findings().len(), 2);
    for finding in report.record_findings() {
        assert_eq!(
            finding.values()[0].value(),
            &crate::OutputValue::Text(crate::rule::term_columns::ABSENT_COLUMN_TEXT.to_string())
        );
    }

    // No row violates the leaf, so the output is never materialized
    // and the plain outcome is reported.
    let batches = aeseq_batches(vec![5, 6]);
    let report = evaluate_target(
        &rule,
        &batches,
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
}

#[test]
fn guarded_missing_columns_project_not_in_dataset() {
    // The fixture shape is a schema-existence tree — a
    // table-scalar evaluation. Every absent output column is
    // directly guarded by a `not_exists` leaf, including the
    // domain-prefixed `--SEQ` output resolved as `ECSEQ`.
    let yaml = SYNTH_PIPE_GUARDED_COLUMNS;
    let rule = parse_rule(yaml);
    assert_eq!(evaluation_grain(&rule), EvaluationGrain::TableScalar);
    let schema = Arc::new(Schema::new(vec![Field::new(
        "USUBJID",
        DataType::Utf8,
        true,
    )]));
    let batches =
        vec![RecordBatch::try_new(schema, vec![text_column(vec![Some("CDISC001")])]).unwrap()];
    let entry = crate::DatasetEntry::new("ec.xpt").with_domain("EC");
    let report = evaluate_target(
        &rule,
        &batches,
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a failing finding");
    let values = finding.values();
    assert_eq!(values.len(), 5);
    let expected = [
        ("STUDYID", "Not in dataset"),
        ("DOMAIN", "Not in dataset"),
        ("USUBJID", "CDISC001"),
        ("POOLID", "Not in dataset"),
        ("ECSEQ", "Not in dataset"),
    ];
    for (output, (name, value)) in values.iter().zip(expected) {
        assert_eq!(output.name(), name);
        assert_eq!(output.value(), value);
    }
    for name in ["STUDYID", "DOMAIN", "POOLID", "ECSEQ"] {
        let output = values
            .iter()
            .find(|output| output.name() == name)
            .expect("sentinel output");
        assert_eq!(output.contributions().len(), 1);
        assert!(output.contributions()[0].rows().is_empty());
        assert_eq!(output.source_dataset_id(), None);
    }
}

#[test]
fn not_exists_guard_rewrites_unreachable_leaves_and_projects_the_sentinel() {
    // Under `any`, a missing column's `not_exists` leaf already
    // fails the group. Another leaf reading the same missing
    // column is unreachable and must not turn the group into a
    // skip; when the finding materializes the missing output is
    // the shared sentinel rather than an invalid output.
    let schema = Arc::new(Schema::new(vec![Field::new("OTHER", DataType::Utf8, true)]));
    let batches = vec![RecordBatch::try_new(schema, vec![text_column(vec![Some("x")])]).unwrap()];
    let mut rule = comparison_rule(vec!["FLAG".to_string()], Vec::new());
    rule.check = TypedCheck::Any(
        (vec![
            TypedCheck::Presence {
                name: NameRef::Column("FLAG".to_string()),
                operator: crate::check::presence::PresenceOperator::NotExists,
            },
            TypedCheck::Comparison(ComparisonLeaf {
                operator: crate::check::comparison::Operator::EqualTo,
                name: NameRef::Column("FLAG".to_string()),
                operand: ComparisonOperand::Text("Y".to_string()),
                conversion: None,
            }),
        ])
        .into(),
    );
    let entry = crate::DatasetEntry::new("ae");
    let report = evaluate_target(
        &rule,
        &batches,
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(
        findings[0].values()[0].value(),
        &crate::OutputValue::Text(crate::rule::term_columns::ABSENT_COLUMN_TEXT.to_string())
    );
}

#[test]
fn exists_guard_under_all_rewrites_unreachable_leaves_and_projects_the_sentinel() {
    // Under `all`, a missing column's `exists` leaf passes and
    // makes the whole conjunction incapable of failing. The
    // sibling leaf on the same missing column therefore folds
    // instead of skipping; the outer `any` can still fail through
    // its real column branch, and the guarded output is sentinel
    // text.
    let batches = aeseq_batches(vec![1]);
    let mut rule = comparison_rule(vec!["FLAG".to_string()], Vec::new());
    rule.check = TypedCheck::Any(
        (vec![
            TypedCheck::All(
                (vec![
                    TypedCheck::Presence {
                        name: NameRef::Column("FLAG".to_string()),
                        operator: crate::check::presence::PresenceOperator::Exists,
                    },
                    TypedCheck::Comparison(ComparisonLeaf {
                        operator: crate::check::comparison::Operator::EqualTo,
                        name: NameRef::Column("FLAG".to_string()),
                        operand: ComparisonOperand::Text("Y".to_string()),
                        conversion: None,
                    }),
                ])
                .into(),
            ),
            TypedCheck::Comparison(ComparisonLeaf {
                operator: crate::check::comparison::Operator::LessThan,
                name: NameRef::Column("AESEQ".to_string()),
                operand: ComparisonOperand::Integer(2),
                conversion: None,
            }),
        ])
        .into(),
    );
    let entry = crate::DatasetEntry::new("ae");
    let report = evaluate_target(
        &rule,
        &batches,
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(
        findings[0].values()[0].value(),
        &crate::OutputValue::Text(crate::rule::term_columns::ABSENT_COLUMN_TEXT.to_string())
    );
}

#[test]
fn absent_column_alternatives_preserve_unrelated_missing_diagnostics() {
    use crate::check::presence::PresenceOperator;
    let comparison = |name: &str| {
        TypedCheck::Comparison(ComparisonLeaf {
            operator: crate::check::comparison::Operator::LessThan,
            name: NameRef::Column(name.to_string()),
            operand: ComparisonOperand::Integer(2),
            conversion: None,
        })
    };
    let presence = |name: &str, operator| TypedCheck::Presence {
        name: NameRef::Column(name.to_string()),
        operator,
    };
    let branch = |children: Vec<TypedCheck>| TypedCheck::All(children.into());
    let guarded = branch(vec![
        presence("--FLAG", PresenceOperator::NotExists),
        comparison("AESEQ"),
    ]);
    let entry = crate::DatasetEntry::new("ae").with_domain("AE");
    let run = |check: TypedCheck, seq: Vec<i64>| {
        let mut rule = comparison_rule(vec!["--FLAG".to_string()], Vec::new());
        rule.check = check;
        evaluate_target(
            &rule,
            &aeseq_batches(seq),
            &entry,
            &HashMap::new(),
            &[],
            &crate::reference::define_xml::ReferenceData::new(),
            &Budget::default(),
        )
    };
    let branches = |leaves| TypedCheck::Any(vec![branch(leaves), guarded.clone()].into());
    let report = run(branches(vec![comparison("--FLAG")]), vec![1, 2]);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().global_row, 0);
    assert_eq!(
        findings[0].values()[0].value(),
        &crate::OutputValue::Text("Not in dataset".to_string())
    );
    let report = run(
        branches(vec![presence("--FLAG", PresenceOperator::Empty)]),
        vec![2],
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
    let report = run(
        branches(vec![
            presence("--FLAG", PresenceOperator::Empty),
            TypedCheck::Comparison(ComparisonLeaf {
                operator: crate::check::comparison::Operator::EqualTo,
                name: NameRef::Column("AESEQ".to_string()),
                operand: ComparisonOperand::Text("bad type".to_string()),
                conversion: None,
            }),
        ]),
        vec![2],
    );
    assert_ne!(report.status(), ExecutionStatus::Succeeded);
    let report = run(
        branches(vec![
            presence("--FLAG", PresenceOperator::Empty),
            comparison("UNRELATED"),
        ]),
        vec![2],
    );
    // The unrelated absent column is not folded into the
    // alternatives: it evaluates as an ordinary missing-column
    // skip instead — no diagnostic, no finding.
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Skip));
    assert!(report.record_findings().is_empty());
}

#[test]
fn row_scan_dataset_projects_guarded_missing_columns_with_real_outputs() {
    // The same sentinel participates in the Dataset row-output
    // projection in declaration order beside real columns.
    let schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("AESEQ", DataType::Int64, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                text_column(vec![Some("01"), Some("02")]),
                Arc::new(Int64Array::from(vec![5, 6])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let mut rule = comparison_rule(vec!["FLAG".to_string(), "USUBJID".to_string()], Vec::new());
    rule.sensitivity = Sensitivity::Dataset;
    rule.check = TypedCheck::Any(
        (vec![
            TypedCheck::Presence {
                name: NameRef::Column("FLAG".to_string()),
                operator: crate::check::presence::PresenceOperator::NotExists,
            },
            TypedCheck::Comparison(ComparisonLeaf {
                operator: crate::check::comparison::Operator::LessThan,
                name: NameRef::Column("AESEQ".to_string()),
                operand: ComparisonOperand::Integer(2),
                conversion: None,
            }),
        ])
        .into(),
    );
    let entry = crate::DatasetEntry::new("ae");
    let report = evaluate_target(
        &rule,
        &batches,
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a failing finding");
    assert_eq!(finding.values().len(), 2);
    assert_eq!(finding.values()[0].name(), "FLAG");
    assert_eq!(finding.values()[0].value(), "Not in dataset");
    assert_eq!(finding.values()[1].name(), "USUBJID");
    assert_eq!(finding.values()[1].value(), "01, 02");
}

#[test]
fn scalar_operation_output_projects_the_typed_value_beside_each_row() {
    use crate::rule::ir::{OperationKind, TableSource, TypedOperation};
    let batches = aeseq_batches(vec![1, 5, 1]);
    let operations = vec![TypedOperation {
        id: "$count".to_string(),
        kind: OperationKind::Count {
            name: None,
            source: TableSource::default(),
        },
        path: "Operations[0]".to_string(),
    }];
    let rule = comparison_rule(vec!["$count".to_string()], operations);
    let entry = crate::DatasetEntry::new("ae");
    let report = evaluate_target(
        &rule,
        &batches,
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    let findings = report.record_findings();
    assert_eq!(findings.len(), 2);
    for finding in findings {
        assert_eq!(finding.values()[0].value(), &crate::OutputValue::Int64(3));
    }
}

#[test]
fn zero_row_target_skips_with_empty_input() {
    let schema = Arc::new(Schema::new(vec![Field::new(
        "AESEQ",
        DataType::Int64,
        true,
    )]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(Int64Array::from(Vec::<i64>::new())) as ArrayRef],
        )
        .unwrap(),
    ];
    let rule = TypedRule {
        metadata: crate::rule::RuleMetadata::default(),
        id: None,
        message: "message".to_string(),
        rule_type: crate::rule::ir::RuleTypeKind::RecordData,
        sensitivity: Sensitivity::Record,
        scope: crate::core::scope::ScopeSpec {
            classes: crate::core::scope::Selector::Any,
            ..crate::core::scope::ScopeSpec::unconstrained()
        },
        operations: Vec::new(),
        check: TypedCheck::All(
            (vec![TypedCheck::Comparison(ComparisonLeaf {
                operator: crate::check::comparison::Operator::LessThan,
                name: NameRef::Column("AESEQ".to_string()),
                operand: ComparisonOperand::Integer(2),
                conversion: None,
            })])
            .into(),
        ),
        matches: Vec::new(),
        output_variables: vec!["AESEQ".to_string()],
        grouping: Vec::new(),
    };
    let entry = crate::DatasetEntry::new("ae");
    let report = evaluate_target(
        &rule,
        &batches,
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Skip));
    assert_eq!(
        report.diagnostic().map(|diagnostic| diagnostic.code),
        Some("empty_input")
    );
    assert!(report.record_findings().is_empty());
}

const TSVALUES_MEMBERSHIP_YAML: &str = r#"
Authorities:
  - Organization: CDISC
    Standards:
      - Name: SDTMIG
        References:
          - Citations:
              - Cited Guidance: example
                Document: IG v3.4
                Item: Specification
                Section: '5.2'
            Origin: SDTM and SDTMIG Conformance Rules
            Rule Identifier:
              Id: CG0000
              Version: '1'
            Version: '2.0'
        Version: '3.4'
Check:
  all:
    - name: $interventional_count
      operator: greater_than_or_equal_to
      value: 1
    - any:
        - name: $tsparmcd_values
          operator: does_not_contain
          value: INTMODEL
          value_is_literal: true
        - name: $tsparmcd_values
          operator: does_not_contain
          value: INTTYPE
          value_is_literal: true
Core:
  Id: CORE-999902
  Status: Published
  Version: '1'
Description: scalar count and membership shape.
Executability: Fully Executable
Operations:
  - filter:
      TSPARMCD: STYPE
      TSVAL: INTERVENTIONAL
    id: $interventional_count
    operator: record_count
  - filter:
      TSPARMCD: INTMODEL
    id: $intmodel_count
    operator: record_count
  - filter:
      TSPARMCD: INTTYPE
    id: $inttype_count
    operator: record_count
  - id: $tsparmcd_values
    name: TSPARMCD
    operator: distinct
Outcome:
  Message: scalar violation
  Output Variables:
    - $interventional_count
    - $intmodel_count
    - $inttype_count
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - TRIAL DESIGN
  Domains:
    Include:
      - TS
Sensitivity: Dataset
"#;

fn ts_batches(rows: Vec<(Option<&str>, Option<&str>)>) -> Vec<RecordBatch> {
    let schema = Arc::new(Schema::new(vec![
        Field::new("TSPARMCD", DataType::Utf8, true),
        Field::new("TSVAL", DataType::Utf8, true),
    ]));
    let (codes, values): (Vec<Option<&str>>, Vec<Option<&str>>) = rows.into_iter().unzip();
    vec![RecordBatch::try_new(schema, vec![text_column(codes), text_column(values)]).unwrap()]
}

fn dataset_sensitivity_report(
    rule: &TypedRule,
    batches: &[RecordBatch],
) -> crate::rule::RuleReport {
    let entry = crate::DatasetEntry::new("ts").with_domain("TS");
    evaluate_target(
        rule,
        batches,
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    )
}

#[test]
fn scalar_count_check_evaluates_once_per_target_regardless_of_rows() {
    // One INTERVENTIONAL row and both desired parameters present:
    // the membership guard holds and no violation exists.
    let rule = parse_rule(TSVALUES_MEMBERSHIP_YAML);
    let batches = ts_batches(vec![
        (Some("STYPE"), Some("INTERVENTIONAL")),
        (Some("INTMODEL"), Some("x")),
        (Some("INTTYPE"), Some("y")),
    ]);
    let report = dataset_sensitivity_report(&rule, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
    assert!(report.dataset_finding().is_none());

    // The INTERVENTIONAL row is present but INTTYPE is missing:
    // the violation holds once for the whole dataset and the
    // scalar values carry the three counts in declaration order.
    let batches = ts_batches(vec![
        (Some("STYPE"), Some("INTERVENTIONAL")),
        (Some("INTMODEL"), Some("x")),
    ]);
    let report = dataset_sensitivity_report(&rule, &batches);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a failing finding");
    assert!(finding.failing_rows().is_empty());
    let scalars = finding.scalar_values();
    assert_eq!(scalars.len(), 3);
    assert_eq!(scalars[0].name(), "$interventional_count");
    assert_eq!(scalars[0].value(), &crate::OutputValue::Int64(1));
    assert_eq!(scalars[1].value(), &crate::OutputValue::Int64(1));
    assert_eq!(scalars[2].value(), &crate::OutputValue::Int64(0));
    assert_eq!(scalars[0].source_dataset_id(), Some("ts"));
}

#[test]
fn scalar_count_check_detects_violation_at_zero_rows() {
    // A zero-row target still evaluates once: the counts are zero
    // and a `$count equal_to 0` violation fires — the row-scan
    // grain would skip instead. This is the spec's deliberate
    // behavior change for table-scalar trees.
    let zero_row = ts_batches(Vec::new());
    let rule = parse_rule(TSVALUES_MEMBERSHIP_YAML);
    // The zero-row counts make `$interventional_count >= 1` false,
    // so this shape passes; build a direct `$count equal_to 0`
    // violation leaf instead.
    let mut rule = rule;
    rule.check = TypedCheck::All(
        (vec![TypedCheck::Comparison(ComparisonLeaf {
            operator: crate::check::comparison::Operator::EqualTo,
            name: NameRef::Operation("$interventional_count".to_string()),
            operand: ComparisonOperand::Integer(0),
            conversion: None,
        })])
        .into(),
    );
    let report = dataset_sensitivity_report(&rule, &zero_row);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a failing finding");
    assert!(finding.failing_rows().is_empty());
    assert_eq!(
        finding.scalar_values()[0].value(),
        &crate::OutputValue::Int64(0)
    );
}

#[test]
fn exists_tree_detects_violation_at_zero_rows_and_projects_column_outputs() {
    // The synthetic fixture shape: `RSEVAL exists` violates when the
    // column is present — even in a zero-row dataset, because
    // existence is schema-level.
    let schema = Arc::new(Schema::new(vec![Field::new(
        "RSEVAL",
        DataType::Utf8,
        true,
    )]));
    let zero_row =
        vec![RecordBatch::try_new(schema.clone(), vec![text_column(Vec::new())]).unwrap()];
    let mut rule = comparison_rule(vec!["RSEVAL".to_string()], Vec::new());
    rule.sensitivity = Sensitivity::Dataset;
    rule.check = TypedCheck::All(
        (vec![TypedCheck::Presence {
            name: NameRef::Column("RSEVAL".to_string()),
            operator: crate::check::presence::PresenceOperator::Exists,
        }])
        .into(),
    );
    let report = dataset_sensitivity_report(&rule, &zero_row);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a failing finding");
    assert!(finding.failing_rows().is_empty());
    assert_eq!(finding.values().len(), 1);
    assert_eq!(finding.values()[0].name(), "RSEVAL");
    assert!(finding.values()[0].contributions().is_empty());

    // Non-zero rows: the same violation projects the column's
    // cells over the whole table — scan-independent.
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![text_column(vec![Some("a"), Some("a"), Some("b")])],
        )
        .unwrap(),
    ];
    let report = dataset_sensitivity_report(&rule, &batches);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a failing finding");
    assert_eq!(finding.values().len(), 1);
    let value = &finding.values()[0];
    assert_eq!(value.value(), "a, b");
    assert_eq!(value.contributions().len(), 2);

    // A schema without RSEVAL passes at any row count.
    let absent = vec![
        RecordBatch::try_new(
            Arc::new(Schema::new(vec![Field::new("OTHER", DataType::Utf8, true)])),
            vec![text_column(vec![Some("a")])],
        )
        .unwrap(),
    ];
    let report = dataset_sensitivity_report(&rule, &absent);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
    assert!(report.dataset_finding().is_none());
}

#[test]
fn row_scan_dataset_collects_failing_rows_and_projects_outputs() {
    // A column comparison row-scans; the Dataset finding carries
    // the failing origins and the column output projected over
    // the whole table, unlike the table-scalar grain's empty
    // rows.
    let schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("AESEQ", DataType::Int64, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                text_column(vec![Some("01"), Some("01"), Some("02")]),
                Arc::new(Int64Array::from(vec![1, 2, 1])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let mut rule = comparison_rule(vec!["USUBJID".to_string()], Vec::new());
    rule.sensitivity = Sensitivity::Dataset;
    let entry = crate::DatasetEntry::new("ae");
    let report = evaluate_target(
        &rule,
        &batches,
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a failing finding");
    // Rows 0 and 2 violate `AESEQ < 2`.
    assert_eq!(finding.failing_rows().len(), 2);
    assert_eq!(finding.failing_rows()[0].row_in_batch, 0);
    assert_eq!(finding.failing_rows()[1].row_in_batch, 2);
    // The column output projects over every row of the table,
    // not only the failing ones.
    assert_eq!(finding.values().len(), 1);
    assert_eq!(finding.values()[0].name(), "USUBJID");
    assert_eq!(finding.values()[0].value(), "01, 02");

    // A passing scan carries no finding and never resolves the
    // outputs.
    let batches = vec![
        RecordBatch::try_new(
            Arc::new(Schema::new(vec![
                Field::new("USUBJID", DataType::Utf8, true),
                Field::new("AESEQ", DataType::Int64, true),
            ])),
            vec![
                text_column(vec![Some("01")]),
                Arc::new(Int64Array::from(vec![5])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let report = evaluate_target(
        &rule,
        &batches,
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
    assert!(report.dataset_finding().is_none());
}

#[test]
fn row_scan_group_regroups_record_findings_by_declared_keys() {
    // The Group sensitivity is a reporting fold, not a check
    // semantics change: the ordinary row scan runs unchanged,
    // then failing rows coalesce under their `Grouping_Variables`
    // key in first-failing-row order.
    let schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("AESEQ", DataType::Int64, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                text_column(vec![Some("01"), Some("02"), Some("01"), Some("02")]),
                Arc::new(Int64Array::from(vec![1, 1, 5, 1])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let mut rule = comparison_rule(vec!["AESEQ".to_string()], Vec::new());
    rule.sensitivity = Sensitivity::Group;
    rule.grouping = vec!["USUBJID".to_string()];
    let entry = crate::DatasetEntry::new("ae");
    let report = evaluate_target(
        &rule,
        &batches,
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    assert!(report.record_findings().is_empty());
    let groups = report.group_findings();
    assert_eq!(groups.len(), 2);

    assert_eq!(groups[0].key().len(), 1);
    assert_eq!(groups[0].key()[0].name(), "USUBJID");
    assert_eq!(
        groups[0].key()[0].value(),
        &crate::OutputValue::Text("01".to_string())
    );
    assert_eq!(groups[0].contributors().len(), 1);
    assert_eq!(groups[0].contributors()[0].origin().row_in_batch, 0);
    assert_eq!(
        groups[0].contributors()[0].values()[0].value(),
        &crate::OutputValue::Int64(1)
    );

    assert_eq!(
        groups[1].key()[0].value(),
        &crate::OutputValue::Text("02".to_string())
    );
    assert_eq!(groups[1].contributors().len(), 2);
    assert_eq!(groups[1].contributors()[0].origin().row_in_batch, 1);
    assert_eq!(groups[1].contributors()[1].origin().row_in_batch, 3);
}

#[test]
fn group_sensitivity_binds_grouping_keys_and_skips_empty_scans() {
    // A missing grouping column is report metadata: while every
    // row passes the check there is no finding to shape, so it
    // stays latent.
    let schema = Arc::new(Schema::new(vec![Field::new(
        "AESEQ",
        DataType::Int64,
        true,
    )]));
    let passing = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(Int64Array::from(vec![5])) as ArrayRef],
        )
        .unwrap(),
    ];
    let mut rule = comparison_rule(vec!["AESEQ".to_string()], Vec::new());
    rule.sensitivity = Sensitivity::Group;
    rule.grouping = vec!["USUBJID".to_string()];
    let entry = crate::DatasetEntry::new("ae");
    let report = evaluate_target(
        &rule,
        &passing,
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
    assert!(report.group_findings().is_empty());

    // With the key present, a zero-row target scans no rows and
    // keeps the Group finding shape empty.
    let schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("AESEQ", DataType::Int64, true),
    ]));
    let zero_row = vec![
        RecordBatch::try_new(
            schema,
            vec![
                text_column(Vec::new()),
                Arc::new(Int64Array::from(Vec::<i64>::new())) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let report = evaluate_target(
        &rule,
        &zero_row,
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Skip));
    assert!(report.group_findings().is_empty());
}

#[test]
fn row_scan_dataset_skips_at_zero_rows_unlike_the_scalar_grain() {
    // The row-scan grain scans no spans for a zero-row target —
    // the spec's skip — in contrast to a table-scalar tree, which
    // evaluates once regardless.
    let schema = Arc::new(Schema::new(vec![Field::new(
        "AESEQ",
        DataType::Int64,
        true,
    )]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(Int64Array::from(Vec::<i64>::new())) as ArrayRef],
        )
        .unwrap(),
    ];
    let mut rule = comparison_rule(vec!["AESEQ".to_string()], Vec::new());
    rule.sensitivity = Sensitivity::Dataset;
    let entry = crate::DatasetEntry::new("ae");
    let report = evaluate_target(
        &rule,
        &batches,
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Skip));
    assert!(report.dataset_finding().is_none());
}

#[test]
fn row_scan_dataset_separates_scalar_outputs_from_column_outputs() {
    // A mixed tree — a row leaf broadcasting a scalar `$id` —
    // row-scans, and the `$id` output lands in `scalar_values`
    // while the column output projects row cells.
    use crate::rule::ir::{OperationKind, TableSource, TypedOperation};
    let schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("AESEQ", DataType::Int64, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                text_column(vec![Some("01"), Some("01"), Some("02")]),
                Arc::new(Int64Array::from(vec![1, 5, 1])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let operations = vec![TypedOperation {
        id: "$count".to_string(),
        kind: OperationKind::Count {
            name: None,
            source: TableSource::default(),
        },
        path: "Operations[0]".to_string(),
    }];
    let mut rule = comparison_rule(
        vec!["$count".to_string(), "USUBJID".to_string()],
        operations,
    );
    rule.sensitivity = Sensitivity::Dataset;
    let entry = crate::DatasetEntry::new("ae");
    let report = evaluate_target(
        &rule,
        &batches,
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a failing finding");
    assert_eq!(finding.failing_rows().len(), 2);
    assert_eq!(finding.scalar_values().len(), 1);
    assert_eq!(finding.scalar_values()[0].name(), "$count");
    assert_eq!(
        finding.scalar_values()[0].value(),
        &crate::OutputValue::Int64(3)
    );
    assert_eq!(finding.scalar_values()[0].source_dataset_id(), Some("ae"));
    assert_eq!(finding.values().len(), 1);
    assert_eq!(finding.values()[0].name(), "USUBJID");
}

#[test]
fn dataset_list_output_keeps_its_only_table_source() {
    let yaml = r#"
Authorities:
  - Organization: CDISC
Check:
  all:
    - name: TSVAL
      operator: equal_to
      value: X
      value_is_literal: true
Core:
  Id: CORE-999903
  Status: Published
  Version: '1'
Description: missing TSPARMCD
Executability: Fully Executable
Operations:
  - id: $source
    name: TSPARMCD
    operator: distinct
  - id: $missing
    name:
      - ADDON
      - HLTSUBJI
    operator: minus
    subtract: $source
Outcome:
  Message: missing TSPARMCD
  Output Variables:
    - $missing
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - TRIAL DESIGN
  Domains:
    Include:
      - TS
Sensitivity: Dataset
"#;
    let target_entry = crate::DatasetEntry::new("ts-id")
        .with_domain("TS")
        .with_class("TRIAL DESIGN");
    let target_batches = ts_table(vec![(Some("ADDON"), Some("X"))]);
    let references = crate::reference::define_xml::ReferenceData::new();
    let budget = Budget::default();
    let entries = [target_entry];
    let rule = parse_rule(yaml);
    let report = evaluate_target(
        &rule,
        &target_batches,
        &target_entry,
        &HashMap::new(),
        &entries,
        &references,
        &budget,
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    assert_eq!(finding.scalar_values().len(), 1);
    let scalar = &finding.scalar_values()[0];
    assert_eq!(scalar.name(), "$missing");
    assert_eq!(scalar.source_dataset_id(), Some("ts-id"));
    let crate::OutputValue::StringList(list) = scalar.value() else {
        panic!("$missing is not a string list")
    };
    assert_eq!(list.values(), &["HLTSUBJI"]);

    let two_table_yaml = yaml.replace(
            "  - id: $missing\n    name:\n      - ADDON\n      - HLTSUBJI\n    operator: minus\n    subtract: $source\n",
            "  - id: $source2\n    name: TSPARMCD\n    operator: distinct\n    domain: DM\n  - id: $missing\n    name: $source2\n    operator: minus\n    subtract: $source\n",
        );
    assert_ne!(two_table_yaml, yaml);
    let dm_batches = ts_table(vec![(Some("HLTSUBJI"), Some("Y"))]);
    let dm_entry = crate::DatasetEntry::new("dm-id").with_domain("DM");
    let entries = [target_entry, dm_entry];
    let source_tables = HashMap::from([("DM".to_string(), dm_batches.as_slice())]);
    let rule = parse_rule(&two_table_yaml);
    let report = evaluate_target(
        &rule,
        &target_batches,
        &target_entry,
        &source_tables,
        &entries,
        &references,
        &budget,
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    let scalar = &finding.scalar_values()[0];
    assert_eq!(scalar.name(), "$missing");
    assert_eq!(scalar.source_dataset_id(), None);
    let crate::OutputValue::StringList(list) = scalar.value() else {
        panic!("$missing is not a string list")
    };
    assert_eq!(list.values(), &["HLTSUBJI"]);
}

#[test]
fn dataset_name_output_resolves_the_submission_attribute() {
    // The CORE-999904 shape: a bare `dataset_name` output carries
    // the submission name attribute — uppercased, as
    // `extract_metadata` defines — beside the `$id` scalars in
    // declaration order, never a same-named column or the domain.
    // `RSEVAL exists` violates when the column is present, even
    // at zero rows — existence is schema-level.
    let schema = Arc::new(Schema::new(vec![Field::new(
        "RSEVAL",
        DataType::Utf8,
        true,
    )]));
    let zero_row = vec![RecordBatch::try_new(schema, vec![text_column(Vec::new())]).unwrap()];
    let yaml = r#"
Authorities:
  - Organization: CDISC
    Standards:
      - Name: SDTMIG
        References:
          - Citations:
              - Cited Guidance: example
                Document: IG v3.4
            Origin: SDTM and SDTMIG Conformance Rules
            Rule Identifier:
              Id: CG0000
              Version: '1'
            Version: '2.0'
        Version: '3.4'
Check:
  all:
    - name: RSEVAL
      operator: exists
Core:
  Id: CORE-999904
  Status: Published
  Version: '1'
Description: the column is missing
Executability: Fully Executable
Operations:
  - id: $count
    operator: record_count
Outcome:
  Message: violation
  Output Variables:
    - dataset_name
    - $count
Rule Type: Record Data
Scope:
  Classes:
    Include:
      - EVENTS
  Domains:
    Include:
      - AE
Sensitivity: Dataset
"#;
    let rule = parse_rule(yaml);
    let entry = crate::DatasetEntry::new("ae.xpt")
        .with_name("ae")
        .with_domain("AE");
    let report = evaluate_target(
        &rule,
        &zero_row,
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a failing finding");
    assert_eq!(finding.scalar_values().len(), 2);
    assert_eq!(finding.scalar_values()[0].name(), "dataset_name");
    assert_eq!(
        finding.scalar_values()[0].value(),
        &crate::OutputValue::Text("AE".to_string())
    );
    assert_eq!(
        finding.scalar_values()[0].source_dataset_id(),
        Some("ae.xpt")
    );
    assert_eq!(finding.scalar_values()[1].name(), "$count");
    assert_eq!(
        finding.scalar_values()[1].value(),
        &crate::OutputValue::Int64(0)
    );
}

#[test]
fn grouped_key_batch_deduplicates_typed_key_tuples_across_batches() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("STUDYID", DataType::Utf8, true),
        Field::new("SEQ", DataType::Int64, true),
    ]));
    let batch = |studies: Vec<Option<&str>>, seqs: Vec<Option<i64>>| {
        RecordBatch::try_new(
            schema.clone(),
            vec![
                text_column(studies),
                Arc::new(Int64Array::from(seqs)) as ArrayRef,
            ],
        )
        .unwrap()
    };
    let batches = vec![
        batch(
            vec![Some(""), None, Some("S1")],
            vec![Some(1), Some(1), None],
        ),
        batch(
            vec![None, Some(""), Some("")],
            vec![Some(1), Some(2), Some(1)],
        ),
    ];
    let metadata = validate_table(&batches).unwrap();
    let (keys, _permit) = grouped_key_batch(
        &batches,
        &metadata,
        &["STUDYID".to_string(), "SEQ".to_string()],
        Some("TS"),
        &Budget::default(),
    )
    .unwrap();

    // First occurrence order is preserved; repeated tuples across
    // batches collapse, while null text remains distinct from ""
    // and a null integer key remains a real key part.
    assert_eq!(keys.num_rows(), 4);
    let studies = keys
        .column(0)
        .as_any()
        .downcast_ref::<StringArray>()
        .unwrap();
    let seqs = keys
        .column(1)
        .as_any()
        .downcast_ref::<Int64Array>()
        .unwrap();
    let observed: Vec<(Option<&str>, Option<i64>)> = (0..keys.num_rows())
        .map(|row| {
            (
                (!studies.is_null(row)).then(|| studies.value(row)),
                (!seqs.is_null(row)).then(|| seqs.value(row)),
            )
        })
        .collect();
    assert_eq!(
        observed,
        vec![
            (Some(""), Some(1)),
            (None, Some(1)),
            (Some("S1"), None),
            (Some(""), Some(2)),
        ]
    );
}

#[test]
fn grouped_key_batch_preserves_numeric_types_and_decimal_scale() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("F32", DataType::Float32, true),
        Field::new("F64", DataType::Float64, true),
        Field::new("DEC", DataType::Decimal128(5, 2), true),
    ]));
    let batch = RecordBatch::try_new(
        schema,
        vec![
            Arc::new(Float32Array::from(vec![
                Some(-0.0),
                Some(0.0),
                Some(f32::NAN),
                Some(0.1),
            ])) as ArrayRef,
            Arc::new(Float64Array::from(vec![
                Some(-0.0),
                Some(0.0),
                Some(f64::NAN),
                Some(0.25),
            ])) as ArrayRef,
            Arc::new(
                Decimal128Array::from(vec![Some(120i128), Some(120), Some(100), None])
                    .with_precision_and_scale(5, 2)
                    .unwrap(),
            ) as ArrayRef,
        ],
    )
    .unwrap();
    let batches = vec![batch];
    let metadata = validate_table(&batches).unwrap();
    let (keys, _permit) = grouped_key_batch(
        &batches,
        &metadata,
        &["F32".to_string(), "F64".to_string(), "DEC".to_string()],
        None,
        &Budget::default(),
    )
    .unwrap();

    assert_eq!(keys.num_rows(), 3);
    assert_eq!(keys.column(0).data_type(), &DataType::Float32);
    assert_eq!(keys.column(1).data_type(), &DataType::Float64);
    assert_eq!(keys.column(2).data_type(), &DataType::Decimal128(5, 2));
    let f32s = keys
        .column(0)
        .as_any()
        .downcast_ref::<Float32Array>()
        .unwrap();
    let f64s = keys
        .column(1)
        .as_any()
        .downcast_ref::<Float64Array>()
        .unwrap();
    let decimals = keys
        .column(2)
        .as_any()
        .downcast_ref::<Decimal128Array>()
        .unwrap();
    assert_eq!(f32s.value(0).to_bits(), (-0.0f32).to_bits());
    assert!(f32s.is_null(1));
    assert_eq!(f32s.value(2), 0.1);
    assert_eq!(f64s.value(0).to_bits(), (-0.0f64).to_bits());
    assert!(f64s.is_null(1));
    assert_eq!(f64s.value(2), 0.25);
    assert_eq!(decimals.value(0), 120);
    assert_eq!(decimals.value(1), 100);
    assert!(decimals.is_null(2));
}

#[test]
fn grouped_only_distinct_membership_evaluates_each_real_group_once() {
    // In the synthetic fixture, the fixed literal is tested against the
    // `TSPARMCD` set of each real `STUDYID` group. Flattening the
    // sets across the table would pass the mixed case because
    // another group contributes SSTDTC; evaluating only the first
    // group would miss the violating middle group.
    let yaml = SYNTH_PIPE_GROUPED_MEMBERSHIP;
    let rule = parse_rule(yaml);
    assert_eq!(evaluation_grain(&rule), EvaluationGrain::GroupedOnly);
    let evaluate = |rows: Vec<(Option<&str>, Option<&str>)>| {
        let schema = Arc::new(Schema::new(vec![
            Field::new("STUDYID", DataType::Utf8, true),
            Field::new("TSPARMCD", DataType::Utf8, true),
        ]));
        let (studies, parameters): (Vec<Option<&str>>, Vec<Option<&str>>) =
            rows.into_iter().unzip();
        let batches = vec![
            RecordBatch::try_new(schema, vec![text_column(studies), text_column(parameters)])
                .unwrap(),
        ];
        let entry = crate::DatasetEntry::new("ts.xpt").with_domain("TS");
        let mut sources = HashMap::new();
        sources.insert("TS".to_string(), batches.as_slice());
        evaluate_target(
            &rule,
            &batches,
            &entry,
            &sources,
            &[],
            &crate::reference::define_xml::ReferenceData::new(),
            &Budget::default(),
        )
    };

    // Every real group carries SSTDTC: no violation.
    let report = evaluate(vec![
        (Some("S1"), Some("SSTDTC")),
        (Some("S1"), Some("OTHER")),
        (Some("S2"), Some("SSTDTC")),
        (Some("S3"), Some("SSTDTC")),
    ]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
    assert!(report.dataset_finding().is_none());

    // S2 lacks SSTDTC even though S1 and S3 carry it: one Dataset
    // finding, with the ungrouped count operation projected. The
    // grouped grain does not attach its group verdict to row
    // origins — groups, not rows, are the evaluated units.
    let report = evaluate(vec![
        (Some("S1"), Some("SSTDTC")),
        (Some("S2"), Some("OTHER")),
        (Some("S2"), Some("OTHER2")),
        (Some("S3"), Some("SSTDTC")),
    ]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a failing finding");
    assert!(finding.failing_rows().is_empty());
    assert_eq!(finding.scalar_values().len(), 1);
    assert_eq!(
        finding.scalar_values()[0].value(),
        &crate::OutputValue::Int64(2)
    );

    // No group carries SSTDTC: the negative fixture shape reports
    // count zero.
    let report = evaluate(vec![
        (Some("S1"), Some("OTHER")),
        (Some("S2"), Some("OTHER")),
    ]);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    assert_eq!(
        report
            .dataset_finding()
            .expect("a failing finding")
            .scalar_values()[0]
            .value(),
        &crate::OutputValue::Int64(0)
    );

    // Null and empty-text keys are distinct real groups. The null
    // group is placed first and passes; if key extraction
    // conflated it with the later empty group, the violating
    // empty group would never be evaluated.
    let report = evaluate(vec![(None, Some("SSTDTC")), (Some(""), Some("OTHER"))]);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));

    // Record reporting binds the group verdict to each actual target row.
    let mut record_rule = parse_rule(yaml);
    record_rule.sensitivity = crate::rule::ir::Sensitivity::Record;
    let schema = Arc::new(Schema::new(vec![
        Field::new("STUDYID", DataType::Utf8, true),
        Field::new("TSPARMCD", DataType::Utf8, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                text_column(vec![Some("S1"), Some("S2"), Some("S2")]),
                text_column(vec![Some("SSTDTC"), Some("OTHER"), Some("EXTRA")]),
            ],
        )
        .unwrap(),
    ];
    let entry = crate::DatasetEntry::new("ts.xpt").with_domain("TS");
    let mut sources = HashMap::new();
    sources.insert("TS".to_string(), batches.as_slice());
    let report = evaluate_target(
        &record_rule,
        &batches,
        &entry,
        &sources,
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    assert_eq!(
        report
            .record_findings()
            .iter()
            .map(|finding| finding.origin().global_row)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    for finding in report.record_findings() {
        assert_eq!(finding.values()[0].value(), &crate::OutputValue::Int64(1));
    }

    // Zero rows mean zero real groups, so the grouped-only grain
    // skips instead of manufacturing a group.
    let report = evaluate(Vec::new());
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Skip));
    assert!(report.dataset_finding().is_none());
}

#[test]
fn grouped_distinct_contains_binds_needle_and_outputs_group_members() {
    let yaml = r#"
Authorities:
  - Organization: CDISC
    Standards: []
Core: {Id: CORE-999999, Status: Published, Version: '1'}
Description: grouped distinct composition probe
Executability: Fully Executable
Rule Type: Record Data
Sensitivity: Group
Grouping_Variables: [SETCD]
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [TX]}
Operations:
  - {id: $members, operator: distinct, name: TXPARMCD, group: [SETCD]}
Check:
  all:
    - {name: $members, operator: does_not_contain, value: WANT, value_is_literal: true}
Outcome:
  Message: missing wanted member
  Output Variables: [$members]
"#;
    let rule = parse_rule(yaml);
    let evaluate = |batches: &Vec<RecordBatch>| {
        let entry = crate::DatasetEntry::new("tx.xpt").with_domain("TX");
        let mut sources = HashMap::new();
        sources.insert("TX".to_string(), batches.as_slice());
        evaluate_target(
            &rule,
            batches,
            &entry,
            &sources,
            &[],
            &crate::reference::define_xml::ReferenceData::new(),
            &Budget::default(),
        )
    };
    let assert_list = |finding: &crate::RecordFinding, expected: &[&str]| {
        let crate::OutputValue::StringList(list) = finding.values()[0].value() else {
            panic!("expected a typed string list");
        };
        assert_eq!(list.values(), expected);
    };

    let batch = RecordBatch::try_from_iter([
        (
            "SETCD",
            text_column(vec![Some("A"), Some("A"), Some("B"), Some("B")]),
        ),
        (
            "TXPARMCD",
            text_column(vec![Some("WANT"), Some("OTHER"), Some("Z"), Some("A")]),
        ),
    ])
    .unwrap();
    let report = evaluate(&vec![batch]);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.group_findings().len(), 1);
    let group = &report.group_findings()[0];
    assert_eq!(
        group.key()[0].value(),
        &crate::OutputValue::Text("B".to_string())
    );
    assert_eq!(group.contributors().len(), 2);
    assert_eq!(group.contributors()[0].origin().row_in_batch, 2);
    assert_eq!(group.contributors()[1].origin().row_in_batch, 3);
    assert_list(&group.contributors()[0], &["A", "Z"]);
    assert_list(&group.contributors()[1], &["A", "Z"]);

    let batch = RecordBatch::try_from_iter([
        (
            "SETCD",
            text_column(vec![Some("A"), Some("A"), Some("B"), Some("B")]),
        ),
        (
            "TXPARMCD",
            text_column(vec![Some("WANT"), Some("OTHER"), Some("Z"), Some("A")]),
        ),
        (
            "WANT",
            text_column(vec![Some("MISSING"), Some("WANT"), Some("A"), Some("Z")]),
        ),
    ])
    .unwrap();
    let report = evaluate(&vec![batch]);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.group_findings().len(), 1);
    let group = &report.group_findings()[0];
    assert_eq!(
        group.key()[0].value(),
        &crate::OutputValue::Text("B".to_string())
    );
    assert_eq!(group.contributors().len(), 2);
    assert_eq!(group.contributors()[0].origin().row_in_batch, 2);
    assert_eq!(group.contributors()[1].origin().row_in_batch, 3);
    assert_list(&group.contributors()[0], &["A", "Z"]);
    assert_list(&group.contributors()[1], &["A", "Z"]);
}

#[test]
fn grouped_numeric_distinct_checks_and_reports_typed_members() {
    let yaml = r#"
Authorities:
  - Organization: CDISC
    Standards: []
Core: {Id: CORE-999999, Status: Published, Version: '1'}
Description: grouped numeric distinct composition probe
Executability: Fully Executable
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [TX]}
Operations:
  - {id: $members, operator: distinct, name: SRC, group: [KEY]}
Check:
  all:
    - {name: MEASURE, operator: is_not_contained_by, value: $members}
Outcome:
  Message: missing numeric member
  Output Variables: [$members]
"#;
    let rule = parse_rule(yaml);
    let budget = Budget::default();
    let batch = RecordBatch::try_from_iter([
        (
            "KEY",
            text_column(vec![Some("A"), Some("A"), Some("A"), None, Some("B")]),
        ),
        (
            "SRC",
            Arc::new(Float64Array::from(vec![
                Some(2.5),
                Some(1.0),
                Some(2.5),
                Some(7.0),
                None,
            ])) as ArrayRef,
        ),
        (
            "MEASURE",
            Arc::new(Float64Array::from(vec![
                Some(1.0),
                Some(7.0),
                Some(f64::NAN),
                Some(7.0),
                Some(1.0),
            ])) as ArrayRef,
        ),
    ])
    .unwrap();
    let entry = crate::DatasetEntry::new("tx.xpt").with_domain("TX");
    let sources = HashMap::new();
    let batches = vec![batch];
    let report = evaluate_target(
        &rule,
        &batches,
        &entry,
        &sources,
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &budget,
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    let findings = report.record_findings();
    assert_eq!(findings.len(), 4);
    let rows: Vec<_> = findings
        .iter()
        .map(|finding| finding.origin().row_in_batch)
        .collect();
    assert_eq!(rows, [1, 2, 3, 4]);
    let expected: [&[f64]; 4] = [&[2.5, 1.0], &[2.5, 1.0], &[], &[]];
    for (finding, expected) in findings.iter().zip(expected) {
        let crate::OutputValue::Float64List(values) = finding.values()[0].value() else {
            panic!("expected a typed float list");
        };
        assert_eq!(values.as_slice(), expected);
    }
    assert!(budget.usage().1 > 0);
    drop(report);
    assert_eq!(budget.usage().1, 0);
}

#[test]
fn grouped_decimal_distinct_compares_scale_independently_and_reports_source_scale() {
    let yaml = r#"
Authorities:
  - Organization: CDISC
    Standards: []
Core: {Id: CORE-999999, Status: Published, Version: '1'}
Description: grouped decimal distinct composition probe
Executability: Fully Executable
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [TX]}
Operations:
  - {id: $members, operator: distinct, name: SRC, group: [KEY]}
Check:
  all:
    - {name: MEASURE, operator: is_not_contained_by, value: $members}
Outcome:
  Message: missing decimal member
  Output Variables: [$members]
"#;
    let rule = parse_rule(yaml);
    let batch = RecordBatch::try_from_iter([
        (
            "KEY",
            text_column(vec![Some("A"), Some("A"), Some("A"), Some("B")]),
        ),
        (
            "SRC",
            Arc::new(
                Decimal128Array::from(vec![Some(120i128), Some(100), Some(120), None])
                    .with_precision_and_scale(5, 2)
                    .unwrap(),
            ) as ArrayRef,
        ),
        (
            "MEASURE",
            Arc::new(
                Decimal128Array::from(vec![Some(12i128), Some(2), Some(12), Some(1)])
                    .with_precision_and_scale(5, 1)
                    .unwrap(),
            ) as ArrayRef,
        ),
    ])
    .unwrap();
    let entry = crate::DatasetEntry::new("tx.xpt").with_domain("TX");
    let report = evaluate_target(
        &rule,
        &[batch],
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    let findings = report.record_findings();
    assert_eq!(
        findings
            .iter()
            .map(|finding| finding.origin().row_in_batch)
            .collect::<Vec<_>>(),
        [1, 3]
    );
    let crate::OutputValue::Decimal128List(values) = findings[0].values()[0].value() else {
        panic!("expected a typed Decimal128 list");
    };
    assert_eq!(values.as_slice(), &[(120i128, 2i8), (100, 2)][..]);
    let crate::OutputValue::Decimal128List(values) = findings[1].values()[0].value() else {
        panic!("expected a typed Decimal128 list");
    };
    assert!(values.is_empty());
}

#[test]
fn grouped_decimal_distinct_rejects_binary_float_needles_before_rows() {
    let yaml = r#"
Authorities:
  - Organization: CDISC
    Standards: []
Core: {Id: CORE-999999, Status: Published, Version: '1'}
Description: grouped decimal distinct composition probe
Executability: Fully Executable
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [TX]}
Operations:
  - {id: $members, operator: distinct, name: SRC, group: [KEY]}
Check:
  all:
    - {name: MEASURE, operator: is_not_contained_by, value: $members}
Outcome:
  Message: missing decimal member
"#;
    let rule = parse_rule(yaml);
    let schema = Arc::new(Schema::new(vec![
        Field::new("KEY", DataType::Utf8, true),
        Field::new("SRC", DataType::Decimal128(5, 2), true),
        Field::new("MEASURE", DataType::Float64, true),
    ]));
    let zero = RecordBatch::try_new(
        schema,
        vec![
            Arc::new(StringArray::from(Vec::<Option<&str>>::new())) as ArrayRef,
            Arc::new(
                Decimal128Array::from(Vec::<Option<i128>>::new())
                    .with_precision_and_scale(5, 2)
                    .unwrap(),
            ) as ArrayRef,
            Arc::new(Float64Array::from(Vec::<Option<f64>>::new())) as ArrayRef,
        ],
    )
    .unwrap();
    let entry = crate::DatasetEntry::new("tx.xpt").with_domain("TX");
    let report = evaluate_target(
        &rule,
        &[zero],
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_ne!(report.status(), ExecutionStatus::Succeeded);
}

#[test]
fn scalar_grain_record_sensitivity_reports_the_verdict_without_row_findings() {
    // A zero-row Record-sensitive table-scalar rule carries its
    // verdict with empty public findings because no rows exist to
    // attach them to.
    let zero_row = ts_batches(Vec::new());
    let mut rule = comparison_rule(vec!["$interventional_count".to_string()], Vec::new());
    rule.operations = vec![crate::rule::ir::TypedOperation {
        id: "$interventional_count".to_string(),
        kind: crate::rule::ir::OperationKind::Count {
            name: None,
            source: crate::rule::ir::TableSource::default(),
        },
        path: "Operations[0]".to_string(),
    }];
    rule.check = TypedCheck::All(
        (vec![TypedCheck::Comparison(ComparisonLeaf {
            operator: crate::check::comparison::Operator::EqualTo,
            name: NameRef::Operation("$interventional_count".to_string()),
            operand: ComparisonOperand::Integer(0),
            conversion: None,
        })])
        .into(),
    );
    let report = dataset_sensitivity_report(&rule, &zero_row);
    // The harness above evaluates with Dataset sensitivity only;
    // rebuild directly for the Record case.
    let _ = report;
    rule.sensitivity = Sensitivity::Record;
    let entry = crate::DatasetEntry::new("ts").with_domain("TS");
    let report = evaluate_target(
        &rule,
        &zero_row,
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    assert!(report.record_findings().is_empty());
}

#[test]
fn record_scan_collects_failing_rows_with_column_outputs() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("AESEQ", DataType::Int64, true),
    ]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![
                text_column(vec![Some("01"), Some("01"), Some("02")]),
                Arc::new(Int64Array::from(vec![1, 2, 1])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let rule = TypedRule {
        metadata: crate::rule::RuleMetadata::default(),
        id: Some("CORE-TEST".to_string()),
        message: "AESEQ is negative".to_string(),
        rule_type: crate::rule::ir::RuleTypeKind::RecordData,
        sensitivity: Sensitivity::Record,
        scope: crate::core::scope::ScopeSpec {
            classes: crate::core::scope::Selector::Any,
            ..crate::core::scope::ScopeSpec::unconstrained()
        },
        operations: Vec::new(),
        check: TypedCheck::All(
            (vec![TypedCheck::Comparison(ComparisonLeaf {
                operator: crate::check::comparison::Operator::LessThan,
                name: NameRef::Column("AESEQ".to_string()),
                operand: ComparisonOperand::Integer(2),
                conversion: None,
            })])
            .into(),
        ),
        matches: Vec::new(),
        output_variables: vec!["USUBJID".to_string(), "AESEQ".to_string()],
        grouping: Vec::new(),
    };
    let entry = crate::DatasetEntry::new("ae");
    let report = evaluate_target(
        &rule,
        &batches,
        &entry,
        &HashMap::new(),
        &[],
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
    );
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].origin().row_in_batch, 0);
    assert_eq!(findings[1].origin().row_in_batch, 2);
    let values = findings[0].values();
    assert_eq!(values.len(), 2);
}

#[test]
fn study_domain_presence_evaluates_once_over_an_empty_submission() {
    let rule = parse_rule(include_str!(
        "../../../../tests/fixtures/composed/ts_domain_presence.yaml"
    ));
    let entries = [];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(None)
        },
    )
    .unwrap();

    assert_eq!(submission.status(), ExecutionStatus::Succeeded);
    assert!(submission.reports().is_empty());
    let study = submission.study().expect("a study report");
    assert_eq!(study.status(), ExecutionStatus::Succeeded);
    assert_eq!(study.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = study.finding().expect("a study finding");
    assert_eq!(
        finding.message(),
        "The required TS dataset is not present in the submission."
    );
    match finding.reason() {
        crate::StudyReason::MissingDomain(domain) => assert_eq!(domain, "TS"),
        other => panic!("expected MissingDomain, got {other:?}"),
    }
    let values = finding.values();
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].name(), "TS");
    assert_eq!(values[0].value(), &crate::OutputValue::Null);
    assert_eq!(values[0].source_dataset_id(), None);
    assert!(
        calls.borrow().is_empty(),
        "a Study presence check must not fetch tables"
    );
}

#[test]
fn define_presence_uses_inventory_without_loading_tables() {
    let yaml = r#"
Authorities:
  - Organization: CDISC
    Standards: []
Check:
  all:
    - name: define_dataset_name
      operator: equal_to
      value: EX
      value_is_literal: true
    - name: define_dataset_has_no_data
      operator: equal_to
      value: false
    - name: filename
      operator: empty
Core:
  Id: CORE-999905
  Status: Published
  Version: '1'
Description: EX must be collected and submitted.
Executability: Fully Executable
Outcome:
  Message: Missing EX dataset.
  Output Variables: [define_dataset_name, define_dataset_has_no_data, filename]
Rule Type: Domain Presence Check against Define XML
Scope:
  Classes:
    Include:
      - ALL
  Domains:
    Include: [ALL]
Sensitivity: Record
"#;
    let rule = parse_rule(yaml);
    let define_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1"><MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
    <ItemGroupDef OID="IG.EX" Name="EX"/>
  </MetaDataVersion></Study>
</ODM>"#;
    let references = crate::reference::define_xml::ReferenceData::new().with_define(Arc::new(
        crate::reference::define_xml::DefineMetadata::from_xml(
            define_xml,
            None,
            None,
            &Budget::default(),
        )
        .expect("the fixture parses"),
    ));
    let entries = [];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &references,
        &Budget::default(),
        |_: &str| -> Result<Option<Vec<RecordBatch>>, std::convert::Infallible> {
            panic!("the presence check never reads a table body")
        },
    )
    .unwrap();
    assert_eq!(submission.status(), ExecutionStatus::Succeeded);
    assert!(submission.reports().is_empty());
    let presence = submission.define_presence().expect("the rule-wide report");
    assert_eq!(presence.outcome(), Some(crate::CheckOutcome::Fail));
    assert_eq!(presence.findings().len(), 1);
    let finding = &presence.findings()[0];
    assert_eq!(finding.item_group_oid(), "IG.EX");
    assert_eq!(finding.submitted_dataset_id(), None);
    assert_eq!(
        finding.values()[0].value(),
        &crate::OutputValue::Text("EX".to_string())
    );
    assert_eq!(
        finding.values()[1].value(),
        &crate::OutputValue::Boolean(false)
    );
    assert_eq!(finding.values()[2].value(), &crate::OutputValue::Null);

    let entries = [crate::DatasetEntry::new("ex.xpt").with_name("EX")];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &references,
        &Budget::default(),
        |_: &str| -> Result<Option<Vec<RecordBatch>>, std::convert::Infallible> {
            panic!("the presence check never reads a table body")
        },
    )
    .unwrap();
    let presence = submission.define_presence().expect("the rule-wide report");
    assert_eq!(presence.outcome(), Some(crate::CheckOutcome::Pass));
    assert!(presence.findings().is_empty());

    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |_: &str| -> Result<Option<Vec<RecordBatch>>, std::convert::Infallible> {
            panic!("the presence check never reads a table body")
        },
    )
    .unwrap();
    let presence = submission.define_presence().expect("the rule-wide report");
    assert_eq!(presence.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        presence.diagnostic().map(|diagnostic| diagnostic.code),
        Some("missing_define")
    );

    let narrowed = yaml.replace("Include: [ALL]", "Include: [EX]");
    let load = crate::rule::yaml::parse_typed_rule(&narrowed)
        .unwrap_or_else(|reject| panic!("the fixture parses: {}", reject.reason.message));
    let diagnostic = load
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "unsupported_definition")
        .expect("the unsupported Scope diagnostic");
    assert_eq!(diagnostic.path, "Scope");
    assert!(diagnostic.position.is_some());
}

#[test]
fn evaluate_submission_assembles_target_reports_for_non_study_rules() {
    let rule = parse_rule(DOMAIN_PRESENCE_YAML);
    let entries = [crate::DatasetEntry::new("ms-id")
        .with_domain("MS")
        .with_file_name("ms.xpt")];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |_| Ok::<_, std::convert::Infallible>(None),
    )
    .unwrap();

    assert_eq!(submission.status(), ExecutionStatus::Succeeded);
    assert_eq!(submission.rule_id(), Some("CORE-999901"));
    assert_eq!(submission.sensitivity(), Some(Sensitivity::Dataset));
    assert_eq!(
        submission.message(),
        Some("MB must be present when MS is present.")
    );
    assert!(submission.study().is_none());
    assert_eq!(submission.reports().len(), 1);
    assert_eq!(submission.reports()[0].dataset_id(), "ms-id");
    assert_eq!(
        submission.reports()[0].outcome(),
        Some(crate::CheckOutcome::Fail)
    );
}

#[test]
fn study_domain_presence_passes_when_the_domain_is_present() {
    let rule = parse_rule(include_str!(
        "../../../../tests/fixtures/composed/ts_domain_presence.yaml"
    ));
    let entries = [
        crate::DatasetEntry::new("ts-id")
            .with_domain("TS")
            .with_file_name("ts.xpt"),
        crate::DatasetEntry::new("ae-id").with_domain("AE"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(None)
        },
    )
    .unwrap();

    assert!(submission.reports().is_empty());
    let study = submission.study().expect("a study report");
    assert_eq!(study.status(), ExecutionStatus::Succeeded);
    assert_eq!(study.outcome(), Some(crate::CheckOutcome::Pass));
    assert!(study.finding().is_none());
    assert!(calls.borrow().is_empty());
}

#[test]
fn study_domain_presence_projects_present_and_absent_domain_outputs() {
    let yaml = include_str!("../../../../tests/fixtures/composed/ts_domain_presence.yaml")
        .replace("    - TS\n", "    - TS\n    - DM\n");
    let rule = parse_rule(&yaml);
    let entries = [
        crate::DatasetEntry::new("dm-id")
            .with_domain("DM")
            .with_file_name("dm.xpt"),
        crate::DatasetEntry::new("ae-id").with_domain("AE"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |_| Ok::<_, std::convert::Infallible>(None),
    )
    .unwrap();

    let finding = submission
        .study()
        .and_then(|study| study.finding())
        .expect("a study finding");
    let values = finding.values();
    assert_eq!(values.len(), 2);
    assert_eq!(values[0].name(), "TS");
    assert_eq!(values[0].value(), &crate::OutputValue::Null);
    assert_eq!(values[0].source_dataset_id(), None);
    assert_eq!(values[1].name(), "DM");
    assert_eq!(
        values[1].value(),
        &crate::OutputValue::Text("dm.xpt".to_string())
    );
    assert_eq!(values[1].source_dataset_id(), Some("dm-id"));
}

#[test]
fn study_domain_presence_is_incomplete_when_domain_metadata_is_unknown() {
    let rule = parse_rule(include_str!(
        "../../../../tests/fixtures/composed/ts_domain_presence.yaml"
    ));
    let entries = [
        crate::DatasetEntry::new("ae-id").with_domain("AE"),
        crate::DatasetEntry::new("unnamed").with_name("ts.xpt"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |_| Ok::<_, std::convert::Infallible>(None),
    )
    .unwrap();

    assert!(submission.reports().is_empty());
    let study = submission.study().expect("a study report");
    assert_eq!(study.status(), ExecutionStatus::Incomplete);
    assert_eq!(study.outcome(), None);
    assert!(study.finding().is_none());
    assert_eq!(
        study.diagnostic().expect("a diagnostic").code,
        "unknown_domain"
    );
}

#[test]
fn study_domain_presence_use_case_is_decided_rule_wide_before_the_inventory() {
    let rule = parse_rule(include_str!(
        "../../../../tests/fixtures/composed/dm_domain_presence.yaml"
    ));
    let entries = [];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    let loader = |id: &str| {
        calls.borrow_mut().push(id.to_string());
        Ok::<_, std::convert::Infallible>(None)
    };

    let sdtm = crate::reference::define_xml::ReferenceData::new()
        .with_scope_context(crate::ScopeContext::tig(Some(crate::TigSubstandard::Sdtm)));
    let submission =
        evaluate_submission(&rule, &inventory, &sdtm, &Budget::default(), loader).unwrap();
    assert_eq!(
        submission.study().expect("a study report").outcome(),
        Some(crate::CheckOutcome::Fail)
    );
    match submission
        .study_finding()
        .expect("a study finding")
        .reason()
    {
        crate::StudyReason::MissingDomain(domain) => assert_eq!(domain, "DM"),
        other => panic!("expected MissingDomain, got {other:?}"),
    }

    let send = crate::reference::define_xml::ReferenceData::new()
        .with_scope_context(crate::ScopeContext::tig(Some(crate::TigSubstandard::Send)));
    let submission =
        evaluate_submission(&rule, &inventory, &send, &Budget::default(), loader).unwrap();
    let study = submission.study().expect("a study report");
    assert_eq!(study.outcome(), Some(crate::CheckOutcome::Skip));
    assert_eq!(
        study.diagnostic().expect("a diagnostic").code,
        "out_of_scope"
    );
    assert!(study.finding().is_none());

    let unknown = crate::reference::define_xml::ReferenceData::new()
        .with_scope_context(crate::ScopeContext::tig(None));
    let submission =
        evaluate_submission(&rule, &inventory, &unknown, &Budget::default(), loader).unwrap();
    let study = submission.study().expect("a study report");
    assert_eq!(study.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        study.diagnostic().expect("a diagnostic").code,
        "missing_scope_attribute"
    );
    assert!(calls.borrow().is_empty());
}

#[test]
fn study_domain_presence_with_grouping_variables_is_unsupported_instead_of_ignoring_them() {
    let yaml = format!(
        "{}\nGrouping_Variables: [TS]\n",
        include_str!("../../../../tests/fixtures/composed/ts_domain_presence.yaml")
    );
    let rule = parse_rule(&yaml);
    let entries = [];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |_| Ok::<_, std::convert::Infallible>(None),
    )
    .unwrap();

    let study = submission.study().expect("a study report");
    assert_eq!(study.status(), ExecutionStatus::Unsupported);
    assert_eq!(
        study.diagnostic().expect("a diagnostic").path.as_deref(),
        Some("Grouping_Variables")
    );
}

const STUDY_DEFINE_XML: &str = r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="MDV.1" def:DefineVersion="2.1">
<ItemGroupDef OID="IG.AE" Name="AE">
  <ItemRef ItemOID="IT.AETERM" Mandatory="No" OrderNumber="1" Role="Result Qualifier"/>
</ItemGroupDef>
<ItemDef OID="IT.AETERM" Name="AETERM" DataType="text">
  <CodeListRef CodeListOID="CL.NVTESTCD"/>
</ItemDef>
<CodeList OID="CL.NVTESTCD" Name="Nervous System Test Code" DataType="text">
  <CodeListItem CodedValue="INTP" OrderNumber="1" def:ExtendedValue="Yes">
    <Alias Context="nci:ExtCodeID" Name="C22222"/>
  </CodeListItem>
  <Alias Context="nci:ExtCodeID" Name="C22222"/>
</CodeList>
</MetaDataVersion></Study></ODM>"#;

fn study_define() -> Arc<crate::DefineMetadata> {
    Arc::new(
        crate::DefineMetadata::from_xml(STUDY_DEFINE_XML, None, None, &Budget::default())
            .expect("the fixture parses"),
    )
}

const TRIAL_DESIGN_IG_JSON: &str = r#"{
        "version": "3.4",
        "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
        "classes": [
            {"name": "Trial Design", "ordinal": "1", "datasets": [
                {"name": "TA", "ordinal": "1", "datasetVariables": []},
                {"name": "TI", "ordinal": "2", "datasetVariables": []}
            ]},
            {"name": "Findings", "ordinal": "2", "datasets": [
                {"name": "AE", "ordinal": "1", "datasetVariables": []}
            ]}
        ]
    }"#;

fn trial_design_library() -> Arc<crate::LibraryMetadata> {
    Arc::new(
        crate::LibraryMetadata::from_json(
            "sdtmig",
            "3.4",
            TRIAL_DESIGN_IG_JSON,
            None,
            &Budget::default(),
        )
        .expect("the fixture parses"),
    )
}

const STUDY_CT_A: &str = r#"{
        "version": "2024-09-27",
        "codelists": [{
            "conceptId": "C22222",
            "submissionValue": "NVTESTCD",
            "extensible": "true",
            "terms": [{"conceptId": "C1", "submissionValue": "INTP"}]
        }]
    }"#;

fn study_ct_package() -> Arc<crate::CtMetadata> {
    Arc::new(
        crate::CtMetadata::from_json("sdtmct-2024-09-27", STUDY_CT_A, &Budget::default())
            .expect("the fixture parses"),
    )
}

fn study_stf_xml(study_id: &str, tags: &[&str]) -> String {
    let doc_content = tags
        .iter()
        .map(|tag| format!("<doc-content><file-tag name=\"{tag}\"/></doc-content>"))
        .collect::<String>();
    format!(
        "<ectd:study xmlns:ectd=\"http://www.ich.org/ectd\">\
             <study-identifier><study-id>{study_id}</study-id></study-identifier>\
             <study-document>{doc_content}</study-document></ectd:study>"
    )
}

fn study_stf_reference(xml: &str) -> crate::reference::define_xml::ReferenceData {
    crate::reference::define_xml::ReferenceData::new().with_stf(Arc::new(
        crate::StfMetadata::from_xml(xml, &Budget::default()).expect("the fixture parses"),
    ))
}

fn evaluate_study_rule(
    rule: &TypedRule,
    entries: &[crate::DatasetEntry<'_>],
    references: &crate::reference::define_xml::ReferenceData,
) -> (crate::SubmissionReport, Vec<String>) {
    let inventory = crate::core::dataset::Inventory::from_entries(entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    let submission = evaluate_submission(rule, &inventory, references, &Budget::default(), |id| {
        calls.borrow_mut().push(id.to_string());
        Ok::<_, std::convert::Infallible>(None)
    })
    .unwrap();
    (submission, calls.into_inner())
}

#[test]
fn study_define_absence_evaluates_once_without_tables() {
    let rule = parse_rule(include_str!(
        "../../../../tests/fixtures/composed/define_document_presence.yaml"
    ));
    let entries = [crate::DatasetEntry::new("ae-id").with_domain("AE")];

    let (submission, calls) = evaluate_study_rule(
        &rule,
        &entries,
        &crate::reference::define_xml::ReferenceData::new(),
    );
    assert!(calls.is_empty());
    assert!(submission.reports().is_empty());
    let finding = submission.study_finding().expect("a study finding");
    assert!(matches!(
        finding.reason(),
        crate::StudyReason::MissingDefineXml
    ));
    assert_eq!(
        finding.message(),
        "The Define-XML document is not present in the submission."
    );

    let references = crate::reference::define_xml::ReferenceData::new().with_define(study_define());
    let (submission, calls) = evaluate_study_rule(&rule, &entries, &references);
    assert!(calls.is_empty());
    assert_eq!(
        submission.study().expect("a study report").outcome(),
        Some(crate::CheckOutcome::Pass)
    );
    assert!(submission.study_finding().is_none());
}

#[test]
fn study_trial_design_datasets_evaluate_submission_wide_operations() {
    let rule = parse_rule(include_str!(
        "../../../../tests/fixtures/composed/trial_design_presence.yaml"
    ));
    let references =
        crate::reference::define_xml::ReferenceData::new().with_library(trial_design_library());
    let entries = [
        crate::DatasetEntry::new("ts-id").with_name("TS"),
        crate::DatasetEntry::new("tv-id").with_name("tv"),
    ];

    let (submission, calls) = evaluate_study_rule(&rule, &entries, &references);
    assert!(calls.is_empty());
    let finding = submission.study_finding().expect("a study finding");
    let expected = ["TA".to_string(), "TI".to_string()];
    let crate::StudyReason::MissingTrialDesignDatasets(domains) = finding.reason() else {
        panic!("expected MissingTrialDesignDatasets");
    };
    assert_eq!(domains.values(), &expected);
    assert_eq!(finding.values().len(), 1);
    assert_eq!(finding.values()[0].name(), "$missing_trial_design_domains");
    let crate::OutputValue::StringList(list) = finding.values()[0].value() else {
        panic!("expected a StringList output");
    };
    assert_eq!(list.values(), &expected);

    let complete = [
        crate::DatasetEntry::new("ta-id").with_name("ta"),
        crate::DatasetEntry::new("ti-id").with_name("TI"),
    ];
    let (submission, _) = evaluate_study_rule(&rule, &complete, &references);
    assert_eq!(
        submission.study().expect("a study report").outcome(),
        Some(crate::CheckOutcome::Pass)
    );

    let (submission, _) = evaluate_study_rule(
        &rule,
        &entries,
        &crate::reference::define_xml::ReferenceData::new(),
    );
    let diagnostic = submission
        .study()
        .and_then(|study| study.diagnostic())
        .expect("a missing-library diagnostic");
    assert_eq!(diagnostic.code, "missing_library");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));

    let swapped = include_str!("../../../../tests/fixtures/composed/trial_design_presence.yaml").replacen(
            "  - operator: standard_domains\n    id: $trial_design_domains\n    domain_class: 'TRIAL DESIGN'\n  - operator: dataset_names\n    id: $dataset_names\n",
            "  - operator: dataset_names\n    id: $dataset_names\n  - operator: standard_domains\n    id: $trial_design_domains\n    domain_class: 'TRIAL DESIGN'\n",
            1,
        );
    let swapped_rule = parse_rule(&swapped);
    let (submission, _) = evaluate_study_rule(&swapped_rule, &entries, &references);
    let finding = submission.study_finding().expect("a study finding");
    let crate::StudyReason::MissingTrialDesignDatasets(domains) = finding.reason() else {
        panic!("expected MissingTrialDesignDatasets");
    };
    assert_eq!(domains.values(), &expected);

    let unnamed = [crate::DatasetEntry::new("unnamed")];
    let (submission, _) = evaluate_study_rule(&rule, &unnamed, &references);
    let diagnostic = submission
        .study()
        .and_then(|study| study.diagnostic())
        .expect("a missing-attribute diagnostic");
    assert_eq!(diagnostic.code, "missing_attribute");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[1]"));
}

#[test]
fn study_duplicate_extended_terms_evaluate_define_and_ct_references() {
    let rule = parse_rule(include_str!(
        "../../../../tests/fixtures/composed/define_extended_term_duplicates.yaml"
    ));
    let references = crate::reference::define_xml::ReferenceData::new()
        .with_define(study_define())
        .with_ct_package(study_ct_package())
        .unwrap();
    let entries = [crate::DatasetEntry::new("ae-id").with_domain("AE")];

    let (submission, calls) = evaluate_study_rule(&rule, &entries, &references);
    assert!(calls.is_empty());
    let finding = submission.study_finding().expect("a study finding");
    let crate::StudyReason::DuplicateExtendedTerms(terms) = finding.reason() else {
        panic!("expected DuplicateExtendedTerms");
    };
    let expected = ["Nervous System Test Code (C22222): INTP".to_string()];
    assert_eq!(terms.values(), &expected);
    let crate::OutputValue::StringList(list) = finding.values()[0].value() else {
        panic!("expected a StringList output");
    };
    assert_eq!(list.values(), &expected);

    let missing_define = crate::reference::define_xml::ReferenceData::new()
        .with_ct_package(study_ct_package())
        .unwrap();
    let (submission, _) = evaluate_study_rule(&rule, &entries, &missing_define);
    let diagnostic = submission
        .study()
        .and_then(|study| study.diagnostic())
        .expect("a missing-reference diagnostic");
    assert_eq!(diagnostic.code, "missing_reference");
}

#[test]
fn stf_metadata_evaluates_once_over_the_parsed_stf() {
    let rule = parse_rule(include_str!(
        "../../../../tests/fixtures/composed/stf_file_tag_presence.yaml"
    ));
    let entries = [crate::DatasetEntry::new("ae-id").with_domain("AE")];
    let missing = study_stf_reference(&study_stf_xml("AA-S107t", &["synopsis"]));

    let (submission, calls) = evaluate_study_rule(&rule, &entries, &missing);
    assert!(calls.is_empty());
    assert!(submission.reports().is_empty());
    let finding = submission.study_finding().expect("a study finding");
    let crate::StudyReason::MissingStfFileTags(tags) = finding.reason() else {
        panic!("expected MissingStfFileTags");
    };
    assert_eq!(
        tags,
        &[
            "data-tabulation-dataset-sdtm".to_string(),
            "data-tabulation-data-definition".to_string(),
        ]
    );
    assert_eq!(finding.values().len(), 1);
    assert_eq!(finding.values()[0].name(), "study_id");
    assert_eq!(
        finding.values()[0].value(),
        &crate::OutputValue::Text("AA-S107t".to_string())
    );

    let complete = study_stf_reference(&study_stf_xml(
        "AA-S107t",
        &[
            "data-tabulation-dataset-sdtm",
            "data-tabulation-data-definition",
        ],
    ));
    let (submission, _) = evaluate_study_rule(&rule, &entries, &complete);
    assert_eq!(
        submission.study().expect("a study report").outcome(),
        Some(crate::CheckOutcome::Pass)
    );

    let (submission, _) = evaluate_study_rule(
        &rule,
        &entries,
        &crate::reference::define_xml::ReferenceData::new(),
    );
    let diagnostic = submission
        .study()
        .and_then(|study| study.diagnostic())
        .expect("a missing-reference diagnostic");
    assert_eq!(diagnostic.code, "missing_reference");
}

#[test]
fn study_record_data_inverse_presence_is_type_valid() {
    let yaml = include_str!("../../../../tests/fixtures/composed/trial_design_presence.yaml")
        .replace("operator: non_empty", "operator: empty");
    let load = crate::rule::yaml::parse_typed_rule(&yaml).unwrap_or_else(|rejection| {
        panic!(
            "unexpected rejection: {} at {:?}",
            rejection.reason.message, rejection.reason.path
        )
    });
    assert!(
        load.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        load.diagnostics
    );
}

#[test]
fn study_reference_capability_guardrails_are_not_producer_shape_gates() {
    let base = include_str!("../../../../tests/fixtures/composed/trial_design_presence.yaml");
    for (yaml, path) in [
        (
            base.replace(
                "  Domains:\n    Include:\n      - ALL",
                "  Domains:\n    Include:\n      - TS",
            ),
            "Scope",
        ),
        (
            format!("{base}\nGrouping_Variables: [STUDYID]"),
            "Grouping_Variables",
        ),
    ] {
        assert_definition_diagnostic(&yaml, "unsupported_definition", path);
    }

    // Producer values, comparison case sensitivity, the emptiness
    // polarity, and the choice of projected set are all typed input
    // semantics rather than exact-shape conformance.
    for yaml in [
        base.replace("domain_class: 'TRIAL DESIGN'", "domain_class: 'FINDINGS'"),
        base.replace("case_sensitive: False", "case_sensitive: true"),
        base.replace("operator: non_empty", "operator: empty"),
        base.replace(
            "  - $missing_trial_design_domains",
            "  - $trial_design_domains",
        ),
    ] {
        let load = crate::rule::yaml::parse_typed_rule(&yaml).unwrap_or_else(|rejection| {
            panic!(
                "unexpected rejection: {} at {:?}",
                rejection.reason.message, rejection.reason.path
            )
        });
        assert!(
            load.diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            load.diagnostics
        );
    }
}

#[test]
fn unimplemented_study_domain_presence_shape_is_a_rule_wide_unsupported_report() {
    let yaml = include_str!("../../../../tests/fixtures/composed/ts_domain_presence.yaml")
        .replace("operator: not_exists", "operator: exists");
    let rule = parse_rule(&yaml);
    let entries = [];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(None)
        },
    )
    .unwrap();

    assert!(submission.reports().is_empty());
    let study = submission.study().expect("a study report");
    assert_eq!(study.status(), ExecutionStatus::Unsupported);
    assert_eq!(study.outcome(), None);
    assert!(study.finding().is_none());
    let diagnostic = study.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "unsupported");
    assert_eq!(diagnostic.path.as_deref(), Some("Check"));
    assert!(calls.borrow().is_empty());
}

#[test]
fn domain_presence_evaluates_the_inventory_without_loading_tables() {
    let rule = parse_rule(DOMAIN_PRESENCE_YAML);
    let entries = [crate::DatasetEntry::new("ms-id")
        .with_domain("MS")
        .with_file_name("ms.xpt")];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    let reports = evaluate_scoped_targets(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(None)
        },
    )
    .unwrap();

    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].status(), ExecutionStatus::Succeeded);
    assert_eq!(reports[0].outcome(), Some(crate::CheckOutcome::Fail));
    assert!(
        calls.borrow().is_empty(),
        "Domain Presence is metadata-only and never fetches a table"
    );
    let finding = reports[0].dataset_finding().expect("a dataset finding");
    assert_eq!(finding.dataset_id(), "ms-id");
    assert!(finding.values().is_empty());
    let scalars = finding.scalar_values();
    assert_eq!(scalars.len(), 2);
    assert_eq!(scalars[0].name(), "MS");
    assert_eq!(
        scalars[0].value(),
        &crate::OutputValue::Text("ms.xpt".to_string())
    );
    assert_eq!(scalars[0].source_dataset_id(), Some("ms-id"));
    assert_eq!(scalars[1].name(), "MB");
    assert_eq!(scalars[1].value(), &crate::OutputValue::Null);
    assert_eq!(scalars[1].source_dataset_id(), None);
}

#[test]
fn domain_presence_binds_variable_exists_and_projects_its_source() {
    let rule = parse_rule(VARIABLE_EXISTS_PRESENCE_YAML);
    let ex_schema = Arc::new(Schema::new(vec![Field::new(
        "EXVAMTU",
        DataType::Utf8,
        true,
    )]));
    let entries = [
        crate::DatasetEntry::new("ex-id")
            .with_domain("EX")
            .with_file_name("ex.xpt")
            .with_schema(&ex_schema),
        crate::DatasetEntry::new("ec-id")
            .with_domain("EC")
            .with_file_name("ec.xpt"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    let reports = evaluate_scoped_targets(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(None)
        },
    )
    .unwrap();

    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0].outcome(), Some(crate::CheckOutcome::Fail));
    assert_eq!(reports[1].outcome(), Some(crate::CheckOutcome::Skip));
    assert!(calls.borrow().is_empty());
    let scalars = reports[0]
        .dataset_finding()
        .expect("a dataset finding")
        .scalar_values();
    assert_eq!(scalars.len(), 1);
    assert_eq!(scalars[0].name(), "$EXVAMTU_EXISTS");
    assert_eq!(scalars[0].value(), &crate::OutputValue::Boolean(true));
    assert_eq!(scalars[0].source_dataset_id(), Some("ex-id"));
}

#[test]
fn domain_presence_passes_without_projecting_outputs() {
    let rule = parse_rule(DOMAIN_PRESENCE_YAML);
    let entries = [
        // MS has no file name: projecting the declared MS output
        // would be incomplete, but the presence of MB makes the
        // check pass before any output is needed.
        crate::DatasetEntry::new("ms-id").with_domain("MS"),
        crate::DatasetEntry::new("mb-id").with_domain("MB"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let reports = evaluate_scoped_targets(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |_| Ok::<_, std::convert::Infallible>(None),
    )
    .unwrap();

    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0].status(), ExecutionStatus::Succeeded);
    assert_eq!(reports[0].outcome(), Some(crate::CheckOutcome::Pass));
    assert!(reports[0].diagnostic().is_none());
    assert!(reports[0].dataset_finding().is_none());
    assert_eq!(reports[1].outcome(), Some(crate::CheckOutcome::Skip));
}

#[test]
fn domain_presence_is_incomplete_when_unknown_domain_metadata_blocks_the_verdict() {
    let rule = parse_rule(DOMAIN_PRESENCE_YAML);
    let entries = [
        crate::DatasetEntry::new("ms-id")
            .with_domain("MS")
            .with_file_name("ms.xpt"),
        // The entry's name is MB, but names never cross into the
        // domain namespace: with no domain attribute the absence
        // of domain MB is undecidable.
        crate::DatasetEntry::new("other").with_name("MB"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let reports = evaluate_scoped_targets(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |_| Ok::<_, std::convert::Infallible>(None),
    )
    .unwrap();

    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0].status(), ExecutionStatus::Incomplete);
    assert_eq!(reports[0].outcome(), None);
    let diagnostic = reports[0].diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "unknown_domain");
    assert_eq!(diagnostic.path.as_deref(), Some("Check"));
}

#[test]
fn domain_presence_reports_output_projection_after_a_failing_verdict() {
    let rule = parse_rule(DOMAIN_PRESENCE_YAML);
    let entries = [crate::DatasetEntry::new("ms-id").with_domain("MS")];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let reports = evaluate_scoped_targets(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |_| Ok::<_, std::convert::Infallible>(None),
    )
    .unwrap();

    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].status(), ExecutionStatus::Incomplete);
    assert!(reports[0].dataset_finding().is_none());
    let diagnostic = reports[0].diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_attribute");
    assert_eq!(
        diagnostic.path.as_deref(),
        Some("Outcome.Output Variables[0]")
    );
}

#[test]
fn domain_presence_ignores_an_unreferenced_nullable_boolean_operation() {
    // `$SEQ_COLLECTED` is a valid independent operation whose
    // Define attribute is absent, so it evaluates to a typed null.
    // The condition never references it; that null must not become
    // a backend error in the Domain Presence verdict.
    let yaml = VARIABLE_EXISTS_PRESENCE_YAML.replace(
            "Operations:\n",
            "Operations:\n  - id: $SEQ_COLLECTED\n    name: EXSEQ\n    operator: define_variable_metadata\n    attribute_name: define_variable_is_collected\n",
        );
    let rule = parse_rule(&yaml);
    let ex_schema = Arc::new(Schema::new(vec![Field::new(
        "EXVAMTU",
        DataType::Utf8,
        true,
    )]));
    let entries = [
        crate::DatasetEntry::new("ex-id")
            .with_name("EX")
            .with_domain("EX")
            .with_schema(&ex_schema),
        crate::DatasetEntry::new("ec-id").with_domain("EC"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let define = crate::reference::define_xml::DefineMetadata::from_xml(
            r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1"><Study OID="S1"><MetaDataVersion OID="MDV.1" def:DefineVersion="2.1"><ItemGroupDef OID="IG.EX" Name="EX"><ItemRef ItemOID="IT.EXSEQ" Mandatory="No" OrderNumber="1"/></ItemGroupDef><ItemDef OID="IT.EXSEQ" Name="EXSEQ" DataType="integer"/></MetaDataVersion></Study></ODM>"#,
            None,
            None,
            &Budget::default(),
        )
        .unwrap();
    let references = crate::reference::define_xml::ReferenceData::new().with_define(define);
    let reports =
        evaluate_scoped_targets(&rule, &inventory, &references, &Budget::default(), |_| {
            Ok::<_, std::convert::Infallible>(None)
        })
        .unwrap();

    assert_eq!(reports.len(), 2);
    assert_eq!(
        reports[0].status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        reports[0].diagnostic()
    );
    assert_eq!(reports[0].outcome(), Some(crate::CheckOutcome::Fail));
}

#[test]
fn domain_presence_with_match_datasets_is_unsupported_instead_of_ignoring_the_match() {
    let yaml = VARIABLE_EXISTS_PRESENCE_YAML.replace(
        "Operations:\n",
        "Match Datasets:\n  - Keys:\n      - USUBJID\n    Name: EX\nOperations:\n",
    );
    let rule = parse_rule(&yaml);
    let ex_schema = Arc::new(Schema::new(vec![Field::new(
        "EXVAMTU",
        DataType::Utf8,
        true,
    )]));
    let entries = [
        crate::DatasetEntry::new("ex-id")
            .with_domain("EX")
            .with_schema(&ex_schema),
        crate::DatasetEntry::new("ec-id").with_domain("EC"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let reports = evaluate_scoped_targets(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |_| Ok::<_, std::convert::Infallible>(None),
    )
    .unwrap();

    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0].status(), ExecutionStatus::Unsupported);
    let diagnostic = reports[0].diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "unsupported");
    assert_eq!(diagnostic.path.as_deref(), Some("Match Datasets"));
}

#[test]
fn domain_presence_reports_an_unresolvable_variable_exists_source() {
    let yaml = VARIABLE_EXISTS_PRESENCE_YAML.replace("domain: EX", "domain: TV");
    let rule = parse_rule(&yaml);
    let ex_schema = Arc::new(Schema::new(vec![Field::new(
        "EXVAMTU",
        DataType::Utf8,
        true,
    )]));
    let entries = [crate::DatasetEntry::new("ex-id")
        .with_domain("EX")
        .with_schema(&ex_schema)];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    let reports = evaluate_scoped_targets(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(None)
        },
    )
    .unwrap();

    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].status(), ExecutionStatus::Incomplete);
    let diagnostic = reports[0].diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "unresolved_reference");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
    assert!(calls.borrow().is_empty());
}

#[test]
fn domain_presence_record_sensitivity_reports_the_single_inventory_row() {
    // The inventory projection is a single-row record space: one
    // row, one column per domain. A holding condition yields one
    // record finding on that row — batch zero, row zero — with the
    // Domain Presence output contract: bare domain names resolve
    // to submission file names, absent domains project null.
    let yaml = DOMAIN_PRESENCE_YAML.replace("Sensitivity: Dataset", "Sensitivity: Record");
    let rule = parse_rule(&yaml);
    let entries = [crate::DatasetEntry::new("ms-id")
        .with_domain("MS")
        .with_file_name("ms.xpt")];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    let reports = evaluate_scoped_targets(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(None)
        },
    )
    .unwrap();

    assert_eq!(reports.len(), 1);
    assert_eq!(
        reports[0].status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        reports[0].diagnostic()
    );
    assert_eq!(reports[0].outcome(), Some(crate::CheckOutcome::Fail));
    assert!(
        calls.borrow().is_empty(),
        "Domain Presence is metadata-only and never fetches a table"
    );
    assert!(reports[0].dataset_finding().is_none());
    let findings = reports[0].record_findings();
    assert_eq!(findings.len(), 1);
    let finding = &findings[0];
    assert_eq!(finding.dataset_id(), "ms-id");
    assert_eq!(finding.message(), "MB must be present when MS is present.");
    let origin = finding.origin();
    assert_eq!(origin.batch_ordinal, 0);
    assert_eq!(origin.row_in_batch, 0);
    assert_eq!(origin.global_row, 0);
    assert!(finding.matched_origin().is_none());
    assert!(finding.variable_name().is_none());
    let values = finding.values();
    assert_eq!(values.len(), 2);
    assert_eq!(values[0].name(), "MS");
    assert_eq!(
        values[0].value(),
        &crate::OutputValue::Text("ms.xpt".to_string())
    );
    assert_eq!(values[1].name(), "MB");
    assert_eq!(values[1].value(), &crate::OutputValue::Null);
}

#[test]
fn domain_presence_record_sensitivity_passes_without_findings() {
    let yaml = DOMAIN_PRESENCE_YAML.replace("Sensitivity: Dataset", "Sensitivity: Record");
    let rule = parse_rule(&yaml);
    let entries = [
        crate::DatasetEntry::new("ms-id")
            .with_domain("MS")
            .with_file_name("ms.xpt"),
        crate::DatasetEntry::new("mb-id")
            .with_domain("MB")
            .with_file_name("mb.xpt"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    let reports = evaluate_scoped_targets(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(None)
        },
    )
    .unwrap();

    assert_eq!(reports.len(), 2);
    assert_eq!(
        reports[0].status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        reports[0].diagnostic()
    );
    assert_eq!(reports[0].outcome(), Some(crate::CheckOutcome::Pass));
    assert!(reports[0].record_findings().is_empty());
    assert!(reports[0].dataset_finding().is_none());
    assert!(
        calls.borrow().is_empty(),
        "Domain Presence is metadata-only and never fetches a table"
    );
}

#[test]
fn domain_presence_record_sensitivity_is_incomplete_when_the_verdict_is_undecidable() {
    let yaml = DOMAIN_PRESENCE_YAML.replace("Sensitivity: Dataset", "Sensitivity: Record");
    let rule = parse_rule(&yaml);
    let entries = [
        crate::DatasetEntry::new("ms-id")
            .with_domain("MS")
            .with_file_name("ms.xpt"),
        crate::DatasetEntry::new("other").with_name("MB"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let reports = evaluate_scoped_targets(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |_| Ok::<_, std::convert::Infallible>(None),
    )
    .unwrap();

    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0].status(), ExecutionStatus::Incomplete);
    assert_eq!(reports[0].outcome(), None);
    assert!(reports[0].record_findings().is_empty());
    let diagnostic = reports[0].diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "unknown_domain");
    assert_eq!(diagnostic.path.as_deref(), Some("Check"));
}

#[test]
fn domain_presence_record_sensitivity_projects_scalar_operation_outputs() {
    let yaml = VARIABLE_EXISTS_PRESENCE_YAML.replace("Sensitivity: Dataset", "Sensitivity: Record");
    let rule = parse_rule(&yaml);
    let ex_schema = Arc::new(Schema::new(vec![Field::new(
        "EXVAMTU",
        DataType::Utf8,
        true,
    )]));
    let entries = [
        crate::DatasetEntry::new("ex-id")
            .with_domain("EX")
            .with_file_name("ex.xpt")
            .with_schema(&ex_schema),
        crate::DatasetEntry::new("ec-id").with_domain("EC"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    let reports = evaluate_scoped_targets(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(None)
        },
    )
    .unwrap();

    assert_eq!(reports.len(), 2);
    assert_eq!(
        reports[0].status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        reports[0].diagnostic()
    );
    assert_eq!(reports[0].outcome(), Some(crate::CheckOutcome::Fail));
    assert!(calls.borrow().is_empty());
    let findings = reports[0].record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].dataset_id(), "ex-id");
    let values = findings[0].values();
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].name(), "$EXVAMTU_EXISTS");
    assert_eq!(values[0].value(), &crate::OutputValue::Boolean(true));
}

#[test]
fn domain_presence_record_sensitivity_with_match_datasets_is_unsupported() {
    // Match Datasets on a Domain Presence Check has unresolved
    // semantics and stays runtime-unsupported before any load at
    // every sensitivity, Record included.
    let yaml = VARIABLE_EXISTS_PRESENCE_YAML
        .replace("Sensitivity: Dataset", "Sensitivity: Record")
        .replace(
            "Operations:\n",
            "Match Datasets:\n  - Keys:\n      - USUBJID\n    Name: EX\nOperations:\n",
        );
    let rule = parse_rule(&yaml);
    let ex_schema = Arc::new(Schema::new(vec![Field::new(
        "EXVAMTU",
        DataType::Utf8,
        true,
    )]));
    let entries = [
        crate::DatasetEntry::new("ex-id")
            .with_domain("EX")
            .with_schema(&ex_schema),
        crate::DatasetEntry::new("ec-id").with_domain("EC"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let reports = evaluate_scoped_targets(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |_| Ok::<_, std::convert::Infallible>(None),
    )
    .unwrap();

    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0].status(), ExecutionStatus::Unsupported);
    let diagnostic = reports[0].diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "unsupported");
    assert_eq!(diagnostic.path.as_deref(), Some("Match Datasets"));
}

#[test]
fn domain_presence_group_sensitivity_remains_unsupported() {
    let yaml = DOMAIN_PRESENCE_YAML.replace(
        "Sensitivity: Dataset",
        "Sensitivity: Group\nGrouping_Variables:\n  - USUBJID",
    );
    let rule = parse_rule(&yaml);
    let entries = [crate::DatasetEntry::new("ms-id")
        .with_domain("MS")
        .with_file_name("ms.xpt")];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let reports = evaluate_scoped_targets(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |_| Ok::<_, std::convert::Infallible>(None),
    )
    .unwrap();

    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].status(), ExecutionStatus::Unsupported);
    let diagnostic = reports[0].diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "unsupported");
    assert_eq!(diagnostic.path.as_deref(), Some("Sensitivity"));
}

/// The synthetic fixture is the published `Sensitivity: Record`
/// Domain Presence shape: the negative submission — DM only — is
/// one error row in the negative scenario; the positive
/// submission carrying EX passes. Both run without a table load.

#[test]
fn scoped_targets_skip_excluded_entries_before_loading_tables() {
    let mut rule = comparison_rule(Vec::new(), Vec::new());
    rule.scope.domains_include = Some(crate::core::scope::Selector::Include(vec![
        "DM".to_string(),
    ]));
    let schema = Arc::new(Schema::new(vec![Field::new(
        "AESEQ",
        DataType::Int64,
        true,
    )]));
    let batches = vec![
        RecordBatch::try_new(
            schema,
            vec![Arc::new(Int64Array::from(vec![3])) as ArrayRef],
        )
        .unwrap(),
    ];
    let entries = [
        crate::DatasetEntry::new("ae").with_domain("AE"),
        crate::DatasetEntry::new("dm").with_domain("DM"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    let reports = evaluate_scoped_targets(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(Some(batches.clone()))
        },
    )
    .unwrap();
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0].outcome(), Some(crate::CheckOutcome::Skip));
    assert_eq!(reports[1].outcome(), Some(crate::CheckOutcome::Pass));
    assert_eq!(
        calls.borrow().as_slice(),
        &["dm".to_string()],
        "the excluded target never fetches its table"
    );
}

#[test]
fn scoped_targets_share_the_table_cache_with_out_of_scope_operation_sources() {
    let mut rule = comparison_rule(Vec::new(), Vec::new());
    rule.scope.domains_include = Some(crate::core::scope::Selector::Include(vec![
        "DM".to_string(),
    ]));
    rule.operations = vec![crate::rule::ir::TypedOperation {
        id: "$count".to_string(),
        kind: crate::rule::ir::OperationKind::Count {
            name: None,
            source: crate::rule::ir::TableSource {
                domain: Some("TV".to_string()),
                filter: Vec::new(),
                group: Vec::new(),
            },
        },
        path: "Operations[0]".to_string(),
    }];
    rule.check = TypedCheck::All(
        (vec![TypedCheck::Comparison(ComparisonLeaf {
            operator: crate::check::comparison::Operator::EqualTo,
            name: NameRef::Operation("$count".to_string()),
            operand: ComparisonOperand::Integer(1),
            conversion: None,
        })])
        .into(),
    );
    let target_schema = Arc::new(Schema::new(vec![Field::new(
        "AESEQ",
        DataType::Int64,
        true,
    )]));
    let target = vec![
        RecordBatch::try_new(
            target_schema,
            vec![Arc::new(Int64Array::from(vec![3])) as ArrayRef],
        )
        .unwrap(),
    ];
    let source_schema = Arc::new(Schema::new(vec![Field::new(
        "TSPARMCD",
        DataType::Utf8,
        true,
    )]));
    let source =
        vec![RecordBatch::try_new(source_schema, vec![text_column(vec![Some("A")])]).unwrap()];
    let entries = [
        crate::DatasetEntry::new("dm1").with_domain("DM"),
        crate::DatasetEntry::new("tv").with_domain("TV"),
        crate::DatasetEntry::new("dm2").with_domain("DM"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    let reports = evaluate_scoped_targets(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(Some(if id == "tv" {
                source.clone()
            } else {
                target.clone()
            }))
        },
    )
    .unwrap();
    assert_eq!(reports.len(), 3);
    assert_eq!(reports[0].outcome(), Some(crate::CheckOutcome::Fail));
    assert_eq!(reports[1].outcome(), Some(crate::CheckOutcome::Skip));
    assert_eq!(reports[2].outcome(), Some(crate::CheckOutcome::Fail));
    let tv_calls = calls
        .borrow()
        .iter()
        .filter(|id| id.as_str() == "tv")
        .count();
    assert_eq!(tv_calls, 1, "both targets share the source fetch");
}

#[test]
fn scoped_targets_resolve_operation_sources_before_fetching_any_table() {
    let mut rule = comparison_rule(Vec::new(), Vec::new());
    rule.scope.domains_include = Some(crate::core::scope::Selector::Include(vec![
        "DM".to_string(),
    ]));
    rule.operations = vec![crate::rule::ir::TypedOperation {
        id: "$count".to_string(),
        kind: crate::rule::ir::OperationKind::Count {
            name: None,
            source: crate::rule::ir::TableSource {
                domain: Some("TV".to_string()),
                filter: Vec::new(),
                group: Vec::new(),
            },
        },
        path: "Operations[0]".to_string(),
    }];
    let entries = [
        crate::DatasetEntry::new("dm").with_domain("DM"),
        crate::DatasetEntry::new("tv-1").with_domain("TV"),
        crate::DatasetEntry::new("tv-2").with_domain("TV"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    let reports = evaluate_scoped_targets(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(None)
        },
    )
    .unwrap();
    assert_eq!(reports.len(), 3);
    assert_eq!(reports[1].outcome(), Some(crate::CheckOutcome::Skip));
    assert_eq!(reports[2].outcome(), Some(crate::CheckOutcome::Skip));
    assert_eq!(reports[0].status(), ExecutionStatus::Incomplete);
    let diagnostic = reports[0].diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "unresolved_reference");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
    assert!(
        calls.borrow().is_empty(),
        "ambiguous metadata resolution precedes even the target fetch"
    );
}

#[test]
fn scoped_targets_propagate_an_unsubmitted_operation_source_as_indeterminate() {
    let mut rule = comparison_rule(Vec::new(), Vec::new());
    rule.operations = vec![crate::rule::ir::TypedOperation {
        id: "$poolids".to_string(),
        kind: crate::rule::ir::OperationKind::Distinct {
            name: "POOLID".to_string(),
            source: crate::rule::ir::TableSource {
                domain: Some("POOLDEF".to_string()),
                filter: Vec::new(),
                group: Vec::new(),
            },
        },
        path: "Operations[0]".to_string(),
    }];
    rule.check = TypedCheck::Any(
        vec![
            TypedCheck::Membership {
                name: NameRef::Column("RSUBJID".to_string()),
                values: crate::rule::ir::MembershipValues::Operation("$poolids".to_string()),
                mode: crate::check::membership::MembershipMode::Whole {
                    negated: true,
                    case_insensitive: false,
                },
                literal: false,
            },
            TypedCheck::Comparison(ComparisonLeaf {
                operator: crate::check::comparison::Operator::LessThan,
                name: NameRef::Column("AESEQ".to_string()),
                operand: ComparisonOperand::Integer(2),
                conversion: None,
            }),
        ]
        .into(),
    );
    let schema = Arc::new(Schema::new(vec![
        Field::new("RSUBJID", DataType::Utf8, true),
        Field::new("AESEQ", DataType::Int64, true),
    ]));
    let target = vec![
        RecordBatch::try_new(
            schema,
            vec![
                text_column(vec![Some("01")]),
                Arc::new(Int64Array::from(vec![1])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let entries = [crate::DatasetEntry::new("dm").with_domain("DM")];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let reports = evaluate_scoped_targets(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            assert_eq!(id, "dm");
            Ok::<_, std::convert::Infallible>(Some(target.clone()))
        },
    )
    .unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].status(), ExecutionStatus::Succeeded);
    assert_eq!(reports[0].outcome(), Some(crate::CheckOutcome::Fail));
}

#[test]
fn scoped_targets_report_a_missing_target_table_before_evaluation() {
    let rule = comparison_rule(Vec::new(), Vec::new());
    let entries = [crate::DatasetEntry::new("ae").with_domain("AE")];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let reports = evaluate_scoped_targets(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |_| Ok::<_, std::convert::Infallible>(None),
    )
    .unwrap();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].status(), ExecutionStatus::Incomplete);
    assert_eq!(
        reports[0].diagnostic().map(|diagnostic| diagnostic.code),
        Some("missing_input")
    );
}
fn visit_table(rows: &[(Option<&str>, Option<f64>, Option<&str>)]) -> Vec<RecordBatch> {
    let schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("VISITNUM", DataType::Float64, true),
        Field::new("VISIT", DataType::Utf8, true),
    ]));
    vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(StringArray::from(
                    rows.iter()
                        .map(|(subject, _, _)| *subject)
                        .collect::<Vec<_>>(),
                )) as ArrayRef,
                Arc::new(Float64Array::from(
                    rows.iter()
                        .map(|(_, number, _)| *number)
                        .collect::<Vec<_>>(),
                )) as ArrayRef,
                Arc::new(StringArray::from(
                    rows.iter().map(|(_, _, visit)| *visit).collect::<Vec<_>>(),
                )) as ArrayRef,
            ],
        )
        .unwrap(),
    ]
}

#[test]
fn combines_source_distinct_with_a_whole_table_uniqueness_leaf() {
    let rule = parse_rule(SYNTH_PIPE_DISTINCT_UNIQUENESS);
    let sv = visit_table(&[
        (Some("S1"), Some(1.0), Some("VISIT 1")),
        (Some("S1"), Some(1.0), Some("VISIT 1")),
        (Some("S1"), Some(2.0), Some("VISIT 2")),
        (Some("S1"), Some(2.0), Some("VISIT 2")),
    ]);
    let tv = visit_table(&[
        (Some("S1"), Some(1.0), Some("VISIT 1")),
        (Some("S1"), Some(3.0), Some("VISIT 3")),
    ]);
    let entries = [
        crate::DatasetEntry::new("sv.xpt").with_domain("SV"),
        crate::DatasetEntry::new("tv.xpt").with_domain("TV"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(Some(match id {
                "sv.xpt" => sv.clone(),
                "tv.xpt" => tv.clone(),
                other => panic!("unexpected table {other}"),
            }))
        },
    )
    .unwrap();

    assert_eq!(submission.reports().len(), 2);
    let sv_report = &submission.reports()[0];
    assert_eq!(sv_report.outcome(), Some(crate::CheckOutcome::Fail));
    let findings = sv_report.record_findings();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].origin().row_in_batch, 0);
    assert_eq!(findings[1].origin().row_in_batch, 1);
    assert_eq!(
        submission.reports()[1].outcome(),
        Some(crate::CheckOutcome::Skip)
    );
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|id| id.as_str() == "tv.xpt")
            .count(),
        1
    );
}

#[test]
fn combines_source_distinct_with_a_relationship_leaf() {
    let rule = parse_rule(SYNTH_PIPE_RELATIONSHIP_DISTINCT);
    let sv = visit_table(&[
        (Some("S1"), Some(100.0), Some("VISIT 1")),
        (Some("S1"), Some(100.0), Some("VISIT ONE HUNDRED")),
        (Some("S1"), Some(200.0), Some("VISIT 2")),
        (Some("S1"), Some(200.0), Some("VISIT 2")),
        (Some("S1"), Some(300.0), Some("UNPLANNED")),
        (Some("S1"), Some(300.0), Some("UNPLANNED DUPLICATE")),
    ]);
    let tv = visit_table(&[
        (Some("S1"), Some(100.0), Some("VISIT 1")),
        (Some("S1"), Some(200.0), Some("VISIT 2")),
    ]);
    let entries = [
        crate::DatasetEntry::new("sv.xpt").with_domain("SV"),
        crate::DatasetEntry::new("tv.xpt").with_domain("TV"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            Ok::<_, std::convert::Infallible>(Some(match id {
                "sv.xpt" => sv.clone(),
                "tv.xpt" => tv.clone(),
                other => panic!("unexpected table {other}"),
            }))
        },
    )
    .unwrap();

    let sv_report = &submission.reports()[0];
    assert_eq!(sv_report.outcome(), Some(crate::CheckOutcome::Fail));
    let findings = sv_report.record_findings();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].origin().row_in_batch, 0);
    assert_eq!(findings[1].origin().row_in_batch, 1);
    let values = findings[0].values();
    assert_eq!(values.len(), 2);
    assert_eq!(values[0].name(), "VISITNUM");
    assert_eq!(values[1].name(), "VISIT");
    assert_eq!(
        submission.reports()[1].outcome(),
        Some(crate::CheckOutcome::Pass)
    );
}
#[test]
fn zero_rows_evaluate_filtered_counts_once() {
    let yaml = SYNTH_PIPE_FILTERED_COUNT;
    let schema = Arc::new(Schema::new(vec![Field::new(
        "TSPARMCD",
        DataType::Utf8,
        true,
    )]));
    let zero_rows = vec![RecordBatch::try_new(schema, vec![text_column(Vec::new())]).unwrap()];
    let entries = [crate::DatasetEntry::new("ts-id")
        .with_domain("TS")
        .with_class("TRIAL DESIGN")];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let evaluate = |rule: &TypedRule| {
        evaluate_submission(
            rule,
            &inventory,
            &crate::reference::define_xml::ReferenceData::new(),
            &Budget::default(),
            |id| {
                assert_eq!(id, "ts-id");
                Ok::<_, std::convert::Infallible>(Some(zero_rows.clone()))
            },
        )
        .unwrap()
    };

    let rule = parse_rule(yaml);
    let submission = evaluate(&rule);
    assert_eq!(submission.reports().len(), 1);
    assert_eq!(
        submission.reports()[0].outcome(),
        Some(crate::CheckOutcome::Pass)
    );

    let zero_rule_yaml = yaml
        .replace(
            "    - name: $randqt_count\n      operator: less_than\n      value: 1\n",
            "",
        )
        .replace(
            "    - name: $trt_count\n      operator: equal_to\n      value: 1\n",
            "    - name: $trt_count\n      operator: equal_to\n      value: 0\n",
        )
        .replace("    - $randqt_count\n", "");
    let zero_rule = parse_rule(&zero_rule_yaml);
    let submission = evaluate(&zero_rule);
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    assert_eq!(finding.scalar_values().len(), 1);
    assert_eq!(finding.scalar_values()[0].name(), "$trt_count");
    assert_eq!(
        finding.scalar_values()[0].value(),
        &crate::OutputValue::Int64(0)
    );
    assert_eq!(
        finding.scalar_values()[0].source_dataset_id(),
        Some("ts-id")
    );
}

/// A TS-shaped text table of `(TSPARMCD, TSVAL)` rows — the two
/// columns the trial-summary parameter rules read.
fn ts_table(rows: Vec<(Option<&str>, Option<&str>)>) -> Vec<RecordBatch> {
    let schema = Arc::new(Schema::new(vec![
        Field::new("TSPARMCD", DataType::Utf8, true),
        Field::new("TSVAL", DataType::Utf8, true),
    ]));
    vec![
        RecordBatch::try_new(
            schema,
            vec![
                text_column(rows.iter().map(|(parmcd, _)| *parmcd).collect()),
                text_column(rows.iter().map(|(_, tsval)| *tsval).collect()),
            ],
        )
        .unwrap(),
    ]
}

/// Evaluates a rule against a single TS-classified `ts-id` entry
/// serving the given table.
fn evaluate_ts(rule: &TypedRule, table: &Vec<RecordBatch>) -> crate::SubmissionReport {
    let entries = [crate::DatasetEntry::new("ts-id")
        .with_domain("TS")
        .with_class("TRIAL DESIGN")];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    evaluate_submission(
        rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            assert_eq!(id, "ts-id");
            Ok::<_, std::convert::Infallible>(Some(table.clone()))
        },
    )
    .unwrap()
}

/// Asserts the dataset finding's scalar outputs pairwise, in
/// declaration order.
fn assert_scalar_outputs(finding: &crate::DatasetFinding, expected: &[(&str, i64)]) {
    let values = finding.scalar_values();
    assert_eq!(values.len(), expected.len());
    for (value, (name, number)) in values.iter().zip(expected) {
        assert_eq!(value.name(), *name);
        assert_eq!(value.value(), &crate::OutputValue::Int64(*number));
    }
}

#[test]
fn duration_format_missing_conditional_parameter() {
    let rule = parse_rule(SYNTH_PIPE_DUR_ISO);
    // Negative: PCLAS absent under an interventional study.
    let negative = ts_table(vec![
        (Some("STYPE"), Some("INTERVENTIONAL")),
        (Some("INTMODEL"), Some("PARALLEL")),
        (Some("INTTYPE"), Some("DRUG")),
        (Some("TRT"), Some("Zanomaline")),
    ]);
    let submission = evaluate_ts(&rule, &negative);
    let report = &submission.reports()[0];
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    assert_scalar_outputs(
        report.dataset_finding().expect("a dataset finding"),
        &[("$STYPE_INTERVENTIONAL", 1), ("$TSPARMCD_PCLAS", 0)],
    );

    // Positive: PCLAS present.
    let positive = ts_table(vec![
        (Some("STYPE"), Some("INTERVENTIONAL")),
        (Some("PCLAS"), Some("Acetylcholine Release Inhibitor")),
    ]);
    let submission = evaluate_ts(&rule, &positive);
    assert_eq!(
        submission.reports()[0].outcome(),
        Some(crate::CheckOutcome::Pass)
    );
}

#[test]
fn date_format_missing_conditional_parameter() {
    let rule = parse_rule(SYNTH_PIPE_DATE_ISO);
    // Negative: TRT absent under an interventional study.
    let negative = ts_table(vec![
        (Some("STYPE"), Some("INTERVENTIONAL")),
        (Some("INTMODEL"), Some("PARALLEL")),
        (Some("PCLAS"), Some("Acetylcholine Release Inhibitor")),
    ]);
    let submission = evaluate_ts(&rule, &negative);
    let report = &submission.reports()[0];
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    assert_scalar_outputs(
        report.dataset_finding().expect("a dataset finding"),
        &[("$STYPE_INTERVENTIONAL", 1), ("$TSPARMCD_TRT", 0)],
    );

    // Positive: TRT present.
    let positive = ts_table(vec![
        (Some("STYPE"), Some("INTERVENTIONAL")),
        (Some("TRT"), Some("Zanomaline")),
    ]);
    let submission = evaluate_ts(&rule, &positive);
    assert_eq!(
        submission.reports()[0].outcome(),
        Some(crate::CheckOutcome::Pass)
    );
}

#[test]
fn projects_grouped_min_dates_per_row_across_datasets() {
    let rule = parse_rule(SYNTH_PIPE_GROUPED_MIN_DATE);
    let dm_table = |rfxstdtc: Option<&str>| {
        let schema = Arc::new(Schema::new(vec![
            Field::new("USUBJID", DataType::Utf8, true),
            Field::new("RFXSTDTC", DataType::Utf8, true),
        ]));
        vec![
            RecordBatch::try_new(
                schema,
                vec![
                    text_column(vec![Some("CDISC001")]),
                    text_column(vec![rfxstdtc]),
                ],
            )
            .unwrap(),
        ]
    };
    // Shaped after the full regression fixtures: 55 EX rows for CDISC001
    // spanning 2012-11-30..2013-01-23, reduced to first/mid/last.
    let ex_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("EXSTDTC", DataType::Utf8, true),
    ]));
    let ex = vec![
        RecordBatch::try_new(
            ex_schema,
            vec![
                text_column(vec![Some("CDISC001"), Some("CDISC001"), Some("CDISC001")]),
                text_column(vec![
                    Some("2012-12-15"),
                    Some("2012-11-30"),
                    Some("2013-01-23"),
                ]),
            ],
        )
        .unwrap(),
    ];
    let entries = [
        crate::DatasetEntry::new("dm.xpt")
            .with_domain("DM")
            .with_class("SPECIAL PURPOSE"),
        crate::DatasetEntry::new("ex.xpt")
            .with_domain("EX")
            .with_class("INTERVENTIONS"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    let evaluate = |table: &Vec<RecordBatch>| {
        let dm = table.clone();
        let ex = ex.clone();
        let calls = &calls;
        evaluate_submission(
            &rule,
            &inventory,
            &crate::reference::define_xml::ReferenceData::new(),
            &Budget::default(),
            move |id| {
                calls.borrow_mut().push(id.to_string());
                Ok::<_, std::convert::Infallible>(Some(match id {
                    "dm.xpt" => dm.clone(),
                    "ex.xpt" => ex.clone(),
                    other => panic!("unexpected table {other}"),
                }))
            },
        )
        .unwrap()
    };

    // Negative: RFXSTDTC (2012-11-29) precedes the earliest EXSTDTC
    // (2012-11-30), so the single DM row violates.
    let submission = evaluate(&dm_table(Some("2012-11-29")));
    assert_eq!(submission.reports().len(), 2);
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().row_in_batch, 0);
    let values = findings[0].values();
    assert_eq!(values.len(), 2);
    assert_eq!(values[0].name(), "RFXSTDTC");
    assert_eq!(
        values[0].value(),
        &crate::OutputValue::Text("2012-11-29".to_string())
    );
    assert_eq!(values[1].name(), "$min_ex_exstdtc");
    assert_eq!(
        values[1].value(),
        &crate::OutputValue::Text("2012-11-30".to_string())
    );
    // EX is out of scope as a target and loads exactly once — as
    // the operation source shared through the table cache.
    assert_eq!(
        submission.reports()[1].outcome(),
        Some(crate::CheckOutcome::Skip)
    );
    assert_eq!(
        calls
            .borrow()
            .iter()
            .filter(|id| id.as_str() == "ex.xpt")
            .count(),
        1
    );

    // Positive: RFXSTDTC equals the earliest EXSTDTC.
    let submission = evaluate(&dm_table(Some("2012-11-30")));
    assert_eq!(
        submission.reports()[0].outcome(),
        Some(crate::CheckOutcome::Pass)
    );
}

/// A minimal define shaped after the regression fixture family: RSCAT in the RS item group references the Clinical
/// Classification codelist carrying NCI ext code C118971.
const RS_DEFINE_FIXTURE: &str = r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="MDV.1" def:DefineVersion="2.1">
<ItemGroupDef OID="IG.RS" Name="RS">
  <ItemRef ItemOID="IT.RS.RSCAT" Mandatory="No" OrderNumber="1"/>
  <ItemRef ItemOID="IT.RS.RSEVAL" Mandatory="No" OrderNumber="2"/>
</ItemGroupDef>
<ItemDef OID="IT.RS.RSCAT" Name="RSCAT" DataType="text">
  <CodeListRef CodeListOID="CL.CCCAT"/>
</ItemDef>
<ItemDef OID="IT.RS.RSEVAL" Name="RSEVAL" DataType="text"/>
<CodeList OID="CL.CCCAT" Name="Category of Clinical Classification" DataType="text">
  <EnumeratedItem CodedValue="HAMD 17" OrderNumber="1"/>
  <Alias Context="nci:ExtCodeID" Name="C118971"/>
</CodeList>
</MetaDataVersion></Study></ODM>"#;

fn rs_define_references() -> crate::reference::define_xml::ReferenceData {
    crate::reference::define_xml::ReferenceData::new().with_define(
        crate::reference::define_xml::DefineMetadata::from_xml(
            RS_DEFINE_FIXTURE,
            None,
            None,
            &Budget::default(),
        )
        .unwrap(),
    )
}

/// An RS-shaped text table with the given evaluator column
/// (`RSEVAL`/`RSEVALID`) present or absent.
fn rs_table(column: Option<&str>) -> Vec<RecordBatch> {
    let mut fields = vec![Field::new("RSCAT", DataType::Utf8, true)];
    let mut columns = vec![text_column(vec![Some("HAMD 17"), Some("HAMD 17")])];
    if let Some(name) = column {
        fields.push(Field::new(name, DataType::Utf8, true));
        columns.push(text_column(vec![Some("PERSON A"), Some("PERSON A")]));
    }
    vec![RecordBatch::try_new(Arc::new(Schema::new(fields)), columns).unwrap()]
}

fn evaluate_rs(
    rule: &TypedRule,
    table: &Vec<RecordBatch>,
    references: &crate::reference::define_xml::ReferenceData,
) -> crate::SubmissionReport {
    let entries = [crate::DatasetEntry::new("rs.xpt")
        .with_name("RS")
        .with_domain("RS")
        .with_class("FINDINGS")];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    evaluate_submission(rule, &inventory, references, &Budget::default(), |id| {
        assert_eq!(id, "rs.xpt");
        Ok::<_, std::convert::Infallible>(Some(table.clone()))
    })
    .unwrap()
}

#[test]
fn define_metadata_gates_a_schema_existence_leaf() {
    let rule = parse_rule(SYNTH_PIPE_DEFINE_METADATA_GATE);
    let references = rs_define_references();

    // Negative: RSEVAL is present while RSCAT's define codelist is
    // the Clinical Classification use case — a table-scalar
    // violation projecting the column's distinct text values.
    let submission = evaluate_rs(&rule, &rs_table(Some("RSEVAL")), &references);
    let report = &submission.reports()[0];
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    assert_eq!(finding.values().len(), 1);
    assert_eq!(finding.values()[0].name(), "RSEVAL");
    assert_eq!(finding.values()[0].value(), "PERSON A");

    // Positive: RSEVAL absent from the dataset schema.
    let submission = evaluate_rs(&rule, &rs_table(None), &references);
    assert_eq!(
        submission.reports()[0].outcome(),
        Some(crate::CheckOutcome::Pass)
    );

    // Beyond the reference fixtures but implied by them: a
    // different codelist code must silence the rule even with
    // RSEVAL present — otherwise the define operand is not wired.
    let other_define = crate::reference::define_xml::ReferenceData::new().with_define(
        crate::reference::define_xml::DefineMetadata::from_xml(
            &RS_DEFINE_FIXTURE.replace("C118971", "C99999"),
            None,
            None,
            &Budget::default(),
        )
        .unwrap(),
    );
    let submission = evaluate_rs(&rule, &rs_table(Some("RSEVAL")), &other_define);
    assert_eq!(
        submission.reports()[0].outcome(),
        Some(crate::CheckOutcome::Pass)
    );
}

/// The synthetic fixture tables shaped small: the target EX
/// rows pair with the DM right table over `USUBJID`, and the
/// unqualified `RFXSTDTC`/`RFXENDTC` leaf and output names
/// resolve to the right side of the join.
fn basic_match_tables() -> (Vec<RecordBatch>, Vec<RecordBatch>) {
    let ex_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("EXENDTC", DataType::Utf8, true),
    ]));
    let ex = vec![
        RecordBatch::try_new(
            ex_schema,
            vec![
                text_column(vec![Some("S1"), Some("S2")]),
                text_column(vec![Some("2018-05-01"), Some("2018-07-01")]),
            ],
        )
        .unwrap(),
    ];
    let dm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("RFXSTDTC", DataType::Utf8, true),
        Field::new("RFXENDTC", DataType::Utf8, true),
    ]));
    let dm = vec![
        RecordBatch::try_new(
            dm_schema,
            vec![
                text_column(vec![Some("S1"), Some("S2")]),
                text_column(vec![Some("2018-04-01"), Some("2018-04-01")]),
                text_column(vec![Some("2018-06-01"), Some("2018-06-01")]),
            ],
        )
        .unwrap(),
    ];
    (ex, dm)
}

fn basic_match_submission(ex: &Vec<RecordBatch>, dm: &Vec<RecordBatch>) -> crate::SubmissionReport {
    let rule = parse_rule(SYNTH_PIPE_BASIC_MATCH);
    let entries = [
        crate::DatasetEntry::new("ex.xpt")
            .with_domain("EX")
            .with_class("INTERVENTIONS"),
        crate::DatasetEntry::new("dm.xpt")
            .with_name("DM")
            .with_domain("DM")
            .with_class("SPECIAL PURPOSE"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            Ok::<_, std::convert::Infallible>(Some(match id {
                "ex.xpt" => ex.clone(),
                "dm.xpt" => dm.clone(),
                other => panic!("unexpected table fetch {other}"),
            }))
        },
    )
    .unwrap()
}

#[test]
fn match_resolution_and_load_order_diagnostics() {
    // The match name resolves by inventory match name, not by
    // domain or dataset id, before any table fetch.
    let rule = parse_rule(SYNTH_PIPE_BASIC_MATCH);
    let (ex, _dm) = basic_match_tables();
    let entries = [
        crate::DatasetEntry::new("ex.xpt")
            .with_domain("EX")
            .with_class("INTERVENTIONS"),
        // The DM entry carries only a domain — no match name.
        crate::DatasetEntry::new("dm.xpt").with_domain("DM"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(None)
        },
    )
    .unwrap();
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "unresolved_reference");
    assert_eq!(diagnostic.path.as_deref(), Some("Match Datasets[0].Name"));
    assert!(
        calls.borrow().is_empty(),
        "match resolution precedes any table fetch"
    );

    // A resolved match whose table is absent reports
    // missing_input at the match item's path.
    let entries = [
        crate::DatasetEntry::new("ex.xpt")
            .with_domain("EX")
            .with_class("INTERVENTIONS"),
        crate::DatasetEntry::new("dm.xpt").with_name("DM"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            Ok::<_, std::convert::Infallible>(match id {
                "ex.xpt" => Some(ex.clone()),
                _ => None,
            })
        },
    )
    .unwrap();
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_input");
    assert_eq!(diagnostic.path.as_deref(), Some("Match Datasets[0]"));
}

#[test]
fn matched_rows_duplicate_per_right_match() {
    // Two DM rows share S2's key: the S2 row pairs once per
    // right origin, in right original order — and both pairs
    // fail because S2's ENDTC precedes every window.
    let ex_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("EXENDTC", DataType::Utf8, true),
    ]));
    let ex = vec![
        RecordBatch::try_new(
            ex_schema,
            vec![
                text_column(vec![Some("S2")]),
                text_column(vec![Some("2018-01-01")]),
            ],
        )
        .unwrap(),
    ];
    let dm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("RFXSTDTC", DataType::Utf8, true),
        Field::new("RFXENDTC", DataType::Utf8, true),
    ]));
    let dm = vec![
        RecordBatch::try_new(
            dm_schema,
            vec![
                text_column(vec![Some("S2"), Some("S2")]),
                text_column(vec![Some("2018-04-01"), Some("2018-05-01")]),
                text_column(vec![Some("2018-06-01"), Some("2018-07-01")]),
            ],
        )
        .unwrap(),
    ];
    let submission = basic_match_submission(&ex, &dm);
    let report = &submission.reports()[0];
    let findings = report.record_findings();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].origin().row_in_batch, 0);
    assert_eq!(findings[1].origin().row_in_batch, 0);
    let (_, first) = findings[0].matched_origin().unwrap();
    let (_, second) = findings[1].matched_origin().unwrap();
    assert_eq!(first.row_in_batch, 0);
    assert_eq!(second.row_in_batch, 1);
}

fn joined_count_submission_with_yaml(
    yaml: &str,
    ae: &Vec<RecordBatch>,
    dm: &Vec<RecordBatch>,
    cm: Option<&Vec<RecordBatch>>,
) -> crate::SubmissionReport {
    let rule = parse_rule(yaml);
    let mut entries = vec![
        crate::DatasetEntry::new("ae.xpt")
            .with_domain("AE")
            .with_class("EVENTS"),
        crate::DatasetEntry::new("dm.xpt")
            .with_name("DM")
            .with_domain("DM")
            .with_class("SPECIAL PURPOSE"),
    ];
    if cm.is_some() {
        entries.push(
            crate::DatasetEntry::new("cm.xpt")
                .with_domain("CM")
                .with_class("INTERVENTIONS"),
        );
    }
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            Ok::<_, std::convert::Infallible>(Some(match id {
                "ae.xpt" => ae.clone(),
                "dm.xpt" => dm.clone(),
                "cm.xpt" => cm.expect("CM is served only when declared").clone(),
                other => panic!("unexpected table fetch {other}"),
            }))
        },
    )
    .unwrap()
}

fn joined_count_report(submission: &crate::SubmissionReport) -> &crate::RuleReport {
    submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "ae.xpt")
        .expect("the AE target report")
}

#[test]
fn joined_grouped_count_reads_a_non_target_source_with_left_keys() {
    let yaml = &SYNTH_PIPE_JOINED_COUNT.replacen(
        "  - domain: AE\n    filter:",
        "  - domain: CM\n    filter:",
        1,
    );
    let ae_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("AEOUT", DataType::Utf8, true),
        Field::new("AESDTH", DataType::Utf8, true),
    ]));
    // B carries qualifying AE cells, but the operation now reads
    // CM. Counting the target would silence the violation and is
    // therefore a decisive wrong answer.
    let ae_rows = [("A", "", ""), ("B", "FATAL", "Y"), ("B", "FATAL", "Y")];
    let ae = vec![
        RecordBatch::try_new(
            ae_schema,
            vec![
                text_column(ae_rows.iter().map(|row| Some(row.0)).collect()),
                text_column(ae_rows.iter().map(|row| Some(row.1)).collect()),
                text_column(ae_rows.iter().map(|row| Some(row.2)).collect()),
            ],
        )
        .unwrap(),
    ];
    let dm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("DTHFL", DataType::Utf8, true),
    ]));
    let dm_rows = [("A", "Y"), ("B", "Y")];
    let dm = vec![
        RecordBatch::try_new(
            dm_schema,
            vec![
                text_column(dm_rows.iter().map(|row| Some(row.0)).collect()),
                text_column(dm_rows.iter().map(|row| Some(row.1)).collect()),
            ],
        )
        .unwrap(),
    ];
    let cm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("AEOUT", DataType::Utf8, true),
        Field::new("AESDTH", DataType::Utf8, true),
    ]));
    let cm_rows = [("A", "FATAL", "Y"), ("B", "LIVING", "N")];
    let cm = vec![
        RecordBatch::try_new(
            cm_schema,
            vec![
                text_column(cm_rows.iter().map(|row| Some(row.0)).collect()),
                text_column(cm_rows.iter().map(|row| Some(row.1)).collect()),
                text_column(cm_rows.iter().map(|row| Some(row.2)).collect()),
            ],
        )
        .unwrap(),
    ];
    let submission = joined_count_submission_with_yaml(&yaml, &ae, &dm, Some(&cm));
    let report = joined_count_report(&submission);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let groups = report.group_findings();
    assert_eq!(groups.len(), 1);
    assert_eq!(
        groups[0].key()[0].value(),
        &crate::OutputValue::Text("B".to_string())
    );
    assert_eq!(
        groups[0].contributors()[0].values()[0].value(),
        &crate::OutputValue::Int64(0)
    );
}

#[test]
fn joined_grouped_count_never_reads_a_left_missing_key_from_the_right() {
    let yaml = &SYNTH_PIPE_JOINED_COUNT
        .replacen(
            "  - domain: AE\n    filter:",
            "  - domain: CM\n    filter:",
            1,
        )
        .replacen(
            "    group:\n      - USUBJID",
            "    group:\n      - GRPID",
            1,
        );
    let ae_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("AEOUT", DataType::Utf8, true),
        Field::new("AESDTH", DataType::Utf8, true),
    ]));
    let ae = vec![
        RecordBatch::try_new(
            ae_schema,
            vec![
                text_column(vec![Some("A")]),
                text_column(vec![Some("")]),
                text_column(vec![Some("")]),
            ],
        )
        .unwrap(),
    ];
    // Both CM (the operation source) and DM (the match right)
    // carry GRPID. The joined projection must still require it on
    // the left rather than falling back to the right column.
    let dm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("DTHFL", DataType::Utf8, true),
        Field::new("GRPID", DataType::Utf8, true),
    ]));
    let dm = vec![
        RecordBatch::try_new(
            dm_schema,
            vec![
                text_column(vec![Some("A")]),
                text_column(vec![Some("Y")]),
                text_column(vec![Some("G1")]),
            ],
        )
        .unwrap(),
    ];
    let cm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("GRPID", DataType::Utf8, true),
        Field::new("AEOUT", DataType::Utf8, true),
        Field::new("AESDTH", DataType::Utf8, true),
    ]));
    let cm = vec![
        RecordBatch::try_new(
            cm_schema,
            vec![
                text_column(vec![Some("A")]),
                text_column(vec![Some("G1")]),
                text_column(vec![Some("")]),
                text_column(vec![Some("")]),
            ],
        )
        .unwrap(),
    ];
    let submission = joined_count_submission_with_yaml(&yaml, &ae, &dm, Some(&cm));
    let report = joined_count_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "evaluation_error");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
}

fn int64_column(rows: Vec<Option<i64>>) -> ArrayRef {
    Arc::new(Int64Array::from(rows)) as ArrayRef
}

/// A target without `TAETORD` cannot evaluate the numeric
/// membership comparison — the TA-side binding reports the column
/// before any scan, exactly like legacy, even though the check's
/// `exists` guards would otherwise fold the violation branches.

const MEDDRA_DEFINE_XML: &str = r#"<?xml version="1.0"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S"><MetaDataVersion OID="M" def:DefineVersion="2.1.0">
    <ItemGroupDef OID="IG.AE" Name="AE"/>
    <ItemGroupDef OID="IG.TS" Name="TS"/>
    <CodeList OID="C"><ExternalCodeList Dictionary="MedDRA" Version="28.1"/></CodeList>
  </MetaDataVersion></Study>
</ODM>"#;

fn meddra_references() -> crate::reference::define_xml::ReferenceData {
    crate::reference::define_xml::ReferenceData::new().with_define(
        crate::reference::define_xml::DefineMetadata::from_xml(
            MEDDRA_DEFINE_XML,
            None,
            None,
            &Budget::default(),
        )
        .unwrap(),
    )
}

fn ts_version_tables(
    ts_rows: &[(&str, &str, Option<&str>)],
) -> (Vec<RecordBatch>, Vec<RecordBatch>) {
    let ae_schema = Arc::new(Schema::new(vec![
        Field::new("STUDYID", DataType::Utf8, true),
        Field::new("AETERM", DataType::Utf8, true),
    ]));
    let ae = vec![
        RecordBatch::try_new(
            ae_schema,
            vec![
                text_column(vec![Some("01"), Some("01")]),
                text_column(vec![Some("TERM"), Some("TERM")]),
            ],
        )
        .unwrap(),
    ];
    let ts_schema = Arc::new(Schema::new(vec![
        Field::new("STUDYID", DataType::Utf8, true),
        Field::new("TSPARMCD", DataType::Utf8, true),
        Field::new("TSVAL", DataType::Utf8, true),
    ]));
    let ts = vec![
        RecordBatch::try_new(
            ts_schema,
            vec![
                text_column(ts_rows.iter().map(|row| Some(row.0)).collect()),
                text_column(ts_rows.iter().map(|row| Some(row.1)).collect()),
                text_column(ts_rows.iter().map(|row| row.2).collect()),
            ],
        )
        .unwrap(),
    ];
    (ae, ts)
}

fn ts_version_submission_with_yaml(
    yaml: &str,
    ae: &Vec<RecordBatch>,
    ts: &Vec<RecordBatch>,
) -> crate::SubmissionReport {
    let rule = parse_rule(yaml);
    let entries = [
        crate::DatasetEntry::new("ae.xpt")
            .with_name("AE")
            .with_domain("AE")
            .with_class("EVENTS"),
        crate::DatasetEntry::new("ts.xpt")
            .with_name("TS")
            .with_domain("TS")
            .with_class("TRIAL DESIGN"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    evaluate_submission(
        &rule,
        &inventory,
        &meddra_references(),
        &Budget::default(),
        |id| {
            Ok::<_, std::convert::Infallible>(Some(match id {
                "ae.xpt" => ae.clone(),
                "ts.xpt" => ts.clone(),
                other => panic!("unexpected table fetch {other}"),
            }))
        },
    )
    .unwrap()
}

#[test]
fn matched_dataset_projects_typed_scalars_in_declaration_order() {
    let yaml = &SYNTH_PIPE_TS_VERSION
        .replacen(
            "    external_dictionary_type: meddra
Outcome:",
            "    external_dictionary_type: meddra
  - id: $row_count
    operator: record_count
Outcome:",
            1,
        )
        .replacen(
            "    - $define_meddra_version
",
            "    - $define_meddra_version
    - $row_count
",
            1,
        );
    let (ae, ts) = ts_version_tables(&[("01", "SSTDTC", Some("2026-04-01"))]);
    let submission = ts_version_submission_with_yaml(&yaml, &ae, &ts);
    let report = &submission.reports()[0];
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a dataset finding");
    let scalars = finding
        .scalar_values()
        .iter()
        .map(|value| (value.name(), value.value(), value.source_dataset_id()))
        .collect::<Vec<_>>();
    assert_eq!(
        scalars,
        [
            (
                "$define_meddra_version",
                &crate::OutputValue::Text("28.1".to_string()),
                None
            ),
            ("$row_count", &crate::OutputValue::Int64(2), Some("ae.xpt")),
        ]
    );
}

/// The synthetic fixture shape reduced to matched CM/DM
/// pairs: `dy(CMSTDTC, DM.RFSTDTC)` is 45, so `CMSTDY` decides
/// whether the rule passes.
fn matched_dy_tables(cmstdy: &[i64]) -> (Vec<RecordBatch>, Vec<RecordBatch>) {
    let cm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("CMSTDY", DataType::Int64, true),
        Field::new("CMSTDTC", DataType::Utf8, true),
    ]));
    let cm = vec![
        RecordBatch::try_new(
            cm_schema,
            vec![
                text_column(vec![Some("S1"); cmstdy.len()]),
                Arc::new(Int64Array::from(
                    cmstdy.iter().map(|value| Some(*value)).collect::<Vec<_>>(),
                )) as ArrayRef,
                text_column(vec![Some("2013-02-18"); cmstdy.len()]),
            ],
        )
        .unwrap(),
    ];
    let dm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("RFSTDTC", DataType::Utf8, true),
    ]));
    let dm = vec![
        RecordBatch::try_new(
            dm_schema,
            vec![
                text_column(vec![Some("S1")]),
                text_column(vec![Some("2013-01-05")]),
            ],
        )
        .unwrap(),
    ];
    (cm, dm)
}

fn matched_dy_submission(cm: &Vec<RecordBatch>, dm: &Vec<RecordBatch>) -> crate::SubmissionReport {
    matched_dy_submission_with_yaml(SYNTH_PIPE_MATCHED_DY, cm, dm)
}

fn matched_dy_submission_with_yaml(
    yaml: &str,
    cm: &Vec<RecordBatch>,
    dm: &Vec<RecordBatch>,
) -> crate::SubmissionReport {
    let rule = parse_rule(yaml);
    let entries = [
        crate::DatasetEntry::new("cm.xpt")
            .with_domain("CM")
            .with_class("INTERVENTIONS"),
        crate::DatasetEntry::new("dm.xpt")
            .with_name("DM")
            .with_domain("DM")
            .with_class("SPECIAL PURPOSE"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            Ok::<_, std::convert::Infallible>(Some(match id {
                "cm.xpt" => cm.clone(),
                "dm.xpt" => dm.clone(),
                other => panic!("unexpected table fetch {other}"),
            }))
        },
    )
    .unwrap()
}

#[test]
fn matched_dy_projects_each_declared_target_date() {
    let (mut cm, dm) = matched_dy_tables(&[44, 45]);
    let mut fields: Vec<_> = cm[0].schema().fields().iter().cloned().collect();
    fields.push(Arc::new(Field::new("CMENDTC", DataType::Utf8, true)));
    let mut columns = cm[0].columns().to_vec();
    columns.push(text_column(vec![Some("2013-01-04"), Some("2013-01-05")]));
    cm[0] = RecordBatch::try_new(Arc::new(Schema::new(fields)), columns).unwrap();
    let yaml = &SYNTH_PIPE_MATCHED_DY
        .replace(
            "Operations:
  - id: $val_stdy
    name: --STDTC
    operator: dy
",
            "Operations:
  - id: $start
    name: CMSTDTC
    operator: dy
  - id: $end
    name: CMENDTC
    operator: dy
",
        )
        .replace("value: $val_stdy", "value: $start")
        .replace(
            "    - name: --STDY
      operator: not_equal_to
      value: $start
",
            "    - name: --STDY
      operator: not_equal_to
      value: $start
    - name: $end
      operator: less_than
      value: 0
",
        )
        .replace(
            "    - $val_stdy
",
            "    - $start
    - $end
",
        );
    let submission = matched_dy_submission_with_yaml(&yaml, &cm, &dm);
    let report = &submission.reports()[0];
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "{:?}",
        report.diagnostic()
    );
    let [finding] = report.record_findings() else {
        panic!("expected exactly one finding");
    };
    assert_eq!(finding.origin().row_in_batch, 0);
    assert_eq!(
        finding
            .matched_origin()
            .map(|(id, row)| (id, row.row_in_batch)),
        Some(("dm.xpt", 0))
    );
    assert_eq!(finding.values()[2].value(), &crate::OutputValue::Int64(45));
    assert_eq!(finding.values()[3].value(), &crate::OutputValue::Int64(-1));
}

#[test]
fn guarded_absent_dy_target_does_not_fall_back_to_the_right_table() {
    let cm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("CMSTDY", DataType::Int64, true),
    ]));
    let cm = vec![
        RecordBatch::try_new(
            cm_schema,
            vec![
                text_column(vec![Some("S1")]),
                Arc::new(Int64Array::from(vec![Some(44)])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    // A same-named right column must not become the dy target.
    let dm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("RFSTDTC", DataType::Utf8, true),
        Field::new("CMSTDTC", DataType::Utf8, true),
    ]));
    let dm = vec![
        RecordBatch::try_new(
            dm_schema,
            vec![
                text_column(vec![Some("S1")]),
                text_column(vec![Some("2013-01-05")]),
                text_column(vec![Some("2013-02-18")]),
            ],
        )
        .unwrap(),
    ];
    let submission = matched_dy_submission(&cm, &dm);
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "cm.xpt")
        .expect("the CM target report");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

#[test]
fn dy_reference_must_be_the_matched_tables_rfstdtc() {
    let cm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("CMSTDY", DataType::Int64, true),
        Field::new("CMSTDTC", DataType::Utf8, true),
        Field::new("RFSTDTC", DataType::Utf8, true),
    ]));
    let cm = vec![
        RecordBatch::try_new(
            cm_schema,
            vec![
                text_column(vec![Some("S1")]),
                Arc::new(Int64Array::from(vec![Some(45)])) as ArrayRef,
                text_column(vec![Some("2013-02-18")]),
                text_column(vec![Some("2013-01-05")]),
            ],
        )
        .unwrap(),
    ];
    let dm_schema = Arc::new(Schema::new(vec![Field::new(
        "USUBJID",
        DataType::Utf8,
        true,
    )]));
    let dm = vec![RecordBatch::try_new(dm_schema, vec![text_column(vec![Some("S1")])]).unwrap()];
    let submission = matched_dy_submission(&cm, &dm);
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "cm.xpt")
        .expect("the CM target report");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_attribute");
    assert!(
        diagnostic.message.contains("DM.RFSTDTC"),
        "diagnostic: {}",
        diagnostic.message
    );
}

#[test]
fn absent_dy_target_is_guarded_by_the_complete_date_leaf() {
    let cm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("CMSTDY", DataType::Int64, true),
    ]));
    let cm = vec![
        RecordBatch::try_new(
            cm_schema,
            vec![
                text_column(vec![Some("S1")]),
                Arc::new(Int64Array::from(vec![Some(45)])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let dm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("RFSTDTC", DataType::Utf8, true),
    ]));
    let dm = vec![
        RecordBatch::try_new(
            dm_schema,
            vec![
                text_column(vec![Some("S1")]),
                text_column(vec![Some("2013-01-05")]),
            ],
        )
        .unwrap(),
    ];
    let submission = matched_dy_submission(&cm, &dm);
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "cm.xpt")
        .expect("the CM target report");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

#[test]
fn unguarded_absent_dy_target_is_incomplete() {
    let cm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("CMSTDY", DataType::Int64, true),
    ]));
    let cm = vec![
        RecordBatch::try_new(
            cm_schema,
            vec![
                text_column(vec![Some("S1")]),
                Arc::new(Int64Array::from(vec![Some(45)])) as ArrayRef,
            ],
        )
        .unwrap(),
    ];
    let dm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("RFSTDTC", DataType::Utf8, true),
    ]));
    let dm = vec![
        RecordBatch::try_new(
            dm_schema,
            vec![
                text_column(vec![Some("S1")]),
                text_column(vec![Some("2013-01-05")]),
            ],
        )
        .unwrap(),
    ];
    let yaml = &SYNTH_PIPE_MATCHED_DY.replacen(
        "    - name: --STDTC\n      operator: is_complete_date\n",
        "",
        1,
    );
    assert_eq!(yaml.matches("is_complete_date").count(), 1);
    let submission = matched_dy_submission_with_yaml(&yaml, &cm, &dm);
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "cm.xpt")
        .expect("the CM target report");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_attribute");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
}

/// The synthetic fixture shape reduced to one linked pair: a
/// PP row links through RELREC to the PC row whose `PCSEQ` the
/// relation row names. The `RELREC.*` check/output names read the
/// PC counterpart table, never the relation table itself.
fn relrec_tables(ppcat: &str) -> (Vec<RecordBatch>, Vec<RecordBatch>, Vec<RecordBatch>) {
    let pp_schema = Arc::new(Schema::new(vec![
        Field::new("STUDYID", DataType::Utf8, true),
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("PPSEQ", DataType::Utf8, true),
        Field::new("PPCAT", DataType::Utf8, true),
        Field::new("PPRFTDTC", DataType::Utf8, true),
    ]));
    let pp = vec![
        RecordBatch::try_new(
            pp_schema,
            vec![
                text_column(vec![Some("ABC-123")]),
                text_column(vec![Some("ABC-123-0001")]),
                text_column(vec![Some("1")]),
                text_column(vec![Some(ppcat)]),
                text_column(vec![Some("2001-02-01T08:35")]),
            ],
        )
        .unwrap(),
    ];
    let pc_schema = Arc::new(Schema::new(vec![
        Field::new("STUDYID", DataType::Utf8, true),
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("PCSEQ", DataType::Utf8, true),
        Field::new("PCTEST", DataType::Utf8, true),
        Field::new("PCRFTDTC", DataType::Utf8, true),
    ]));
    let pc = vec![
        RecordBatch::try_new(
            pc_schema,
            vec![
                text_column(vec![Some("ABC-123")]),
                text_column(vec![Some("ABC-123-0001")]),
                text_column(vec![Some("1")]),
                text_column(vec![Some("StudyDrug")]),
                text_column(vec![Some("2001-02-01T08:35")]),
            ],
        )
        .unwrap(),
    ];
    let rel_schema = Arc::new(Schema::new(vec![
        Field::new("STUDYID", DataType::Utf8, true),
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("RELID", DataType::Utf8, true),
        Field::new("RDOMAIN", DataType::Utf8, true),
        Field::new("IDVAR", DataType::Utf8, true),
        Field::new("IDVARVAL", DataType::Utf8, true),
    ]));
    let relrec = vec![
        RecordBatch::try_new(
            rel_schema,
            vec![
                text_column(vec![Some("ABC-123"), Some("ABC-123")]),
                text_column(vec![Some("ABC-123-0001"), Some("ABC-123-0001")]),
                text_column(vec![Some("1"), Some("1")]),
                text_column(vec![Some("PC"), Some("PP")]),
                text_column(vec![Some("PCSEQ"), Some("PPSEQ")]),
                text_column(vec![Some("1"), Some("1")]),
            ],
        )
        .unwrap(),
    ];
    (pp, pc, relrec)
}

#[test]
fn relrec_resolution_and_load_order_diagnostics() {
    let rule = parse_rule(SYNTH_PIPE_RELREC);
    let (pp, pc, _) = relrec_tables("DRUGX");
    // An unsubmitted explicit wildcard no longer resolves before
    // table access: the relation table loads first because an empty
    // relationship can prove the pairing empty. Here that table is
    // missing, so input absence is the diagnostic.
    let entries = [
        crate::DatasetEntry::new("pp.xpt")
            .with_domain("PP")
            .with_class("FINDINGS"),
        crate::DatasetEntry::new("relrec.xpt")
            .with_name("RELREC")
            .with_domain("RELREC")
            .with_class("RELATIONSHIP"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(None)
        },
    )
    .unwrap();
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_input");
    assert_eq!(diagnostic.path.as_deref(), Some("Match Datasets[0]"));
    assert_eq!(calls.borrow().as_slice(), ["relrec.xpt"]);

    // A resolved counterpart and relation pair load beside the
    // target; a missing relation table reports at the match item.
    let entries = [
        crate::DatasetEntry::new("pp.xpt")
            .with_domain("PP")
            .with_class("FINDINGS"),
        crate::DatasetEntry::new("pc.xpt")
            .with_domain("PC")
            .with_class("FINDINGS"),
        crate::DatasetEntry::new("relrec.xpt")
            .with_name("RELREC")
            .with_domain("RELREC")
            .with_class("RELATIONSHIP"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            Ok::<_, std::convert::Infallible>(match id {
                "pp.xpt" => Some(pp.clone()),
                "pc.xpt" => Some(pc.clone()),
                _ => None,
            })
        },
    )
    .unwrap();
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_input");
    assert_eq!(diagnostic.path.as_deref(), Some("Match Datasets[0]"));

    // A missing target domain is a metadata input problem before
    // any table load: RELREC cannot filter relation rows without it.
    let entries = [
        crate::DatasetEntry::new("pp.xpt").with_class("FINDINGS"),
        crate::DatasetEntry::new("pc.xpt")
            .with_domain("PC")
            .with_class("SPECIAL PURPOSE"),
        crate::DatasetEntry::new("relrec.xpt")
            .with_name("RELREC")
            .with_domain("RELREC")
            .with_class("RELATIONSHIP"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    // Widen only the domain Scope selector so the missing target
    // domain reaches the RELREC contract rather than scope's own
    // undecidable-domain diagnostic.
    let domainless_rule =
        parse_rule(&SYNTH_PIPE_RELREC.replacen("      - PP\n", "      - ALL\n", 1));
    let submission = evaluate_submission(
        &domainless_rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(None)
        },
    )
    .unwrap();
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_attribute");
    assert_eq!(diagnostic.path.as_deref(), Some("Match Datasets[0]"));
    assert!(
        calls.borrow().is_empty(),
        "the target-domain requirement precedes every table fetch"
    );
}

fn child_link_submission(sm: &Vec<RecordBatch>, tm: &Vec<RecordBatch>) -> crate::SubmissionReport {
    let rule = parse_rule(SYNTH_PIPE_CHILD_LINK);
    child_link_submission_with_rule(&rule, sm, tm)
}

fn child_link_submission_with_rule(
    rule: &crate::rule::ir::TypedRule,
    sm: &Vec<RecordBatch>,
    tm: &Vec<RecordBatch>,
) -> crate::SubmissionReport {
    let entries = [
        crate::DatasetEntry::new("sm.xpt")
            .with_domain("SM")
            .with_class("SPECIAL PURPOSE"),
        crate::DatasetEntry::new("tm.xpt")
            .with_name("TM")
            .with_domain("TM"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    evaluate_submission(
        rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            Ok::<_, std::convert::Infallible>(Some(match id {
                "sm.xpt" => sm.clone(),
                "tm.xpt" => tm.clone(),
                other => panic!("unexpected table fetch {other}"),
            }))
        },
    )
    .unwrap()
}

#[test]
fn rebases_uniqueness_to_original_left_rows() {
    let sm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("MIDSTYPE", DataType::Utf8, true),
    ]));
    let sm_row = |schema: &Arc<Schema>| {
        RecordBatch::try_new(
            schema.clone(),
            vec![
                text_column(vec![Some("S1")]),
                text_column(vec![Some("DIAGNOSIS")]),
            ],
        )
        .unwrap()
    };
    // The duplicate source rows cross a batch boundary: rebasing
    // must use the original `(batch, row)` coordinates rather than
    // a joined span position.
    let sm = vec![sm_row(&sm_schema), sm_row(&sm_schema)];
    let tm_schema = Arc::new(Schema::new(vec![
        Field::new("MIDSTYPE", DataType::Utf8, true),
        Field::new("TMRPT", DataType::Utf8, true),
    ]));
    let tm = vec![
        RecordBatch::try_new(
            tm_schema.clone(),
            vec![
                text_column(vec![Some("DIAGNOSIS")]),
                text_column(vec![Some("N")]),
            ],
        )
        .unwrap(),
    ];
    let submission = child_link_submission(&sm, &tm);
    let report = &submission.reports()[0];
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].origin().batch_ordinal, 0);
    assert_eq!(findings[0].origin().row_in_batch, 0);
    assert_eq!(findings[1].origin().batch_ordinal, 1);
    assert_eq!(findings[1].origin().row_in_batch, 0);
    for finding in findings {
        let (_, matched) = finding.matched_origin().expect("a matched origin");
        assert_eq!(matched.batch_ordinal, 0);
        assert_eq!(matched.row_in_batch, 0);
        let names: Vec<_> = finding.values().iter().map(|value| value.name()).collect();
        assert_eq!(names, ["MIDSTYPE", "TMRPT"]);
    }

    // One unique left row duplicated by two right matches is not
    // a source-table duplicate. A joined-row evaluation would see
    // the copied pair twice and incorrectly fail both rows.
    let sm = vec![sm_row(&sm_schema)];
    let tm = vec![
        RecordBatch::try_new(
            tm_schema,
            vec![
                text_column(vec![Some("DIAGNOSIS"), Some("DIAGNOSIS")]),
                text_column(vec![Some("N"), Some("N")]),
            ],
        )
        .unwrap(),
    ];
    let submission = child_link_submission(&sm, &tm);
    let report = &submission.reports()[0];
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

fn sortedness_submission(sm: &Vec<RecordBatch>, tm: &Vec<RecordBatch>) -> crate::SubmissionReport {
    let rule = parse_rule(SYNTH_PIPE_SORTEDNESS);
    let entries = [
        crate::DatasetEntry::new("sm.xpt")
            .with_domain("SM")
            .with_class("SPECIAL PURPOSE"),
        crate::DatasetEntry::new("tm.xpt")
            .with_name("TM")
            .with_domain("TM"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            Ok::<_, std::convert::Infallible>(Some(match id {
                "sm.xpt" => sm.clone(),
                "tm.xpt" => tm.clone(),
                other => panic!("unexpected table fetch {other}"),
            }))
        },
    )
    .unwrap()
}

#[test]
fn rebases_sortedness_to_original_left_rows() {
    let sm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("MIDS", DataType::Utf8, true),
        Field::new("MIDSTYPE", DataType::Utf8, true),
        Field::new("SMSTDTC", DataType::Utf8, true),
    ]));
    let sm_table = |mids: Vec<Option<&str>>, dates: Vec<Option<&str>>| {
        let count = mids.len();
        vec![
            RecordBatch::try_new(
                sm_schema.clone(),
                vec![
                    text_column(vec![Some("S1"); count]),
                    text_column(mids),
                    text_column(vec![Some("DKA Event"); count]),
                    text_column(dates),
                ],
            )
            .unwrap(),
        ]
    };
    let tm = vec![
        RecordBatch::try_new(
            Arc::new(Schema::new(vec![
                Field::new("MIDSTYPE", DataType::Utf8, true),
                Field::new("TMRPT", DataType::Utf8, true),
            ])),
            vec![
                text_column(vec![Some("DKA Event")]),
                text_column(vec![Some("Y")]),
            ],
        )
        .unwrap(),
    ];

    // Dates sort rows 1,2,3 while the numeric suffixes run 1,3,2:
    // only the two rank mismatches fail. The order leaf must read
    // the original SM table even though the check itself scans
    // joined SM/TM pairs.
    let sm = sm_table(
        vec![Some("DKA1"), Some("DKA3"), Some("DKA2")],
        vec![Some("2007-10-01"), Some("2007-10-02"), Some("2007-10-03")],
    );
    let submission = sortedness_submission(&sm, &tm);
    let report = &submission.reports()[0];
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].origin().row_in_batch, 1);
    assert_eq!(findings[1].origin().row_in_batch, 2);
    assert_eq!(
        findings[0].values()[0].value(),
        &crate::OutputValue::Text("DKA3".to_string())
    );
    assert_eq!(
        findings[1].values()[0].value(),
        &crate::OutputValue::Text("DKA2".to_string())
    );

    // Correctly sequenced suffixes pass the same composition.
    let sm = sm_table(
        vec![Some("DKA1"), Some("DKA2")],
        vec![Some("2007-10-01"), Some("2007-10-02")],
    );
    let submission = sortedness_submission(&sm, &tm);
    assert_eq!(
        submission.reports()[0].outcome(),
        Some(crate::CheckOutcome::Pass)
    );
}

#[test]
fn right_source_table_check_uses_original_right_rows_not_join_copies() {
    // Move the fixture's uniqueness leaf wholly to the right
    // table. Two left rows match the same single right row, so the
    // joined scan contains two copies of it. The uniqueness verdict
    // must still come from the original one-row TM table and pass.
    let yaml = &SYNTH_PIPE_CHILD_LINK.replace(
        "    - name: MIDSTYPE\n      operator: is_not_unique_set\n      value: USUBJID",
        "    - name: TM.TMRPT\n      operator: is_not_unique_set\n      value: TM.MIDSTYPE",
    );
    let rule = parse_rule(&yaml);
    let sm = vec![
        RecordBatch::try_new(
            Arc::new(Schema::new(vec![
                Field::new("USUBJID", DataType::Utf8, true),
                Field::new("MIDSTYPE", DataType::Utf8, true),
            ])),
            vec![
                text_column(vec![Some("S1"), Some("S2")]),
                text_column(vec![Some("DIAGNOSIS"), Some("DIAGNOSIS")]),
            ],
        )
        .unwrap(),
    ];
    let tm = vec![
        RecordBatch::try_new(
            Arc::new(Schema::new(vec![
                Field::new("MIDSTYPE", DataType::Utf8, true),
                Field::new("TMRPT", DataType::Utf8, true),
            ])),
            vec![
                text_column(vec![Some("DIAGNOSIS")]),
                text_column(vec![Some("N")]),
            ],
        )
        .unwrap(),
    ];
    let submission = child_link_submission_with_rule(&rule, &sm, &tm);
    let report = &submission.reports()[0];
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
}

#[test]
fn unreachable_table_check_is_not_evaluated_on_a_source_table() {
    // `ZZ exists` passes when ZZ is absent, so the `all` group
    // cannot fail and the sibling uniqueness leaf is unreachable.
    // The match pipeline must notice the leaf disappeared from the
    // bound plan instead of binding ZZ on a source table and
    // surfacing a missing-column error.
    let yaml = &SYNTH_PIPE_CHILD_LINK
        .replace(
            "    - name: MIDSTYPE\n      operator: is_not_unique_set\n      value: USUBJID",
            "    - name: ZZ\n      operator: exists\n    - name: ZZ\n      operator: is_not_unique_set\n      value: ZZ",
        );
    let rule = parse_rule(&yaml);
    let sm = vec![
        RecordBatch::try_new(
            Arc::new(Schema::new(vec![
                Field::new("USUBJID", DataType::Utf8, true),
                Field::new("MIDSTYPE", DataType::Utf8, true),
            ])),
            vec![
                text_column(vec![Some("S1")]),
                text_column(vec![Some("DIAGNOSIS")]),
            ],
        )
        .unwrap(),
    ];
    let tm = vec![
        RecordBatch::try_new(
            Arc::new(Schema::new(vec![
                Field::new("MIDSTYPE", DataType::Utf8, true),
                Field::new("TMRPT", DataType::Utf8, true),
            ])),
            vec![
                text_column(vec![Some("DIAGNOSIS")]),
                text_column(vec![Some("N")]),
            ],
        )
        .unwrap(),
    ];
    let submission = child_link_submission_with_rule(&rule, &sm, &tm);
    let report = &submission.reports()[0];
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
}

#[test]
fn mixed_source_table_check_reports_unsupported_instead_of_evaluating() {
    // The rebase is defined only when every column of one
    // whole-table leaf resolves to the same original table. Moving
    // the fixture's grouping key to the qualified right table makes
    // the leaf mixed; it must fail explicitly rather than count
    // copied joined rows or invent a pairwise table scope.
    let yaml = &SYNTH_PIPE_CHILD_LINK.replace("value: USUBJID", "value: TM.MIDSTYPE");
    let rule = parse_rule(&yaml);
    let sm = vec![
        RecordBatch::try_new(
            Arc::new(Schema::new(vec![
                Field::new("USUBJID", DataType::Utf8, true),
                Field::new("MIDSTYPE", DataType::Utf8, true),
            ])),
            vec![
                text_column(vec![Some("S1")]),
                text_column(vec![Some("DIAGNOSIS")]),
            ],
        )
        .unwrap(),
    ];
    let tm = vec![
        RecordBatch::try_new(
            Arc::new(Schema::new(vec![
                Field::new("MIDSTYPE", DataType::Utf8, true),
                Field::new("TMRPT", DataType::Utf8, true),
            ])),
            vec![
                text_column(vec![Some("DIAGNOSIS")]),
                text_column(vec![Some("N")]),
            ],
        )
        .unwrap(),
    ];
    let submission = child_link_submission_with_rule(&rule, &sm, &tm);
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "unsupported");
    assert_eq!(diagnostic.path.as_deref(), Some("Match Datasets[0]"));
}

fn ds_dm_submission(
    rule: &crate::rule::ir::TypedRule,
    ds: &Vec<RecordBatch>,
    dm: &Vec<RecordBatch>,
) -> crate::SubmissionReport {
    let entries = [
        crate::DatasetEntry::new("ds.xpt")
            .with_domain("DS")
            .with_class("EVENTS"),
        crate::DatasetEntry::new("dm.xpt")
            .with_name("DM")
            .with_domain("DM")
            .with_class("SPECIAL PURPOSE"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    evaluate_submission(
        rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            Ok::<_, std::convert::Infallible>(Some(match id {
                "ds.xpt" => ds.clone(),
                "dm.xpt" => dm.clone(),
                other => panic!("unexpected table fetch {other}"),
            }))
        },
    )
    .unwrap()
}

fn date_comparison_submission(
    ds: &Vec<RecordBatch>,
    dm: &Vec<RecordBatch>,
) -> crate::SubmissionReport {
    let rule = parse_rule(SYNTH_PIPE_DATE_COMPARISON);
    ds_dm_submission(&rule, ds, dm)
}

fn date_extrema_rows_submission(
    ds: &Vec<RecordBatch>,
    dm: &Vec<RecordBatch>,
) -> crate::SubmissionReport {
    let rule = parse_rule(SYNTH_PIPE_DATE_EXTREMA_ROWS);
    ds_dm_submission(&rule, ds, dm)
}

#[test]
fn binds_grouped_date_extrema_on_the_left_side_of_date_comparisons() {
    let ds_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("DSTERM", DataType::Utf8, true),
        Field::new("DSDECOD", DataType::Utf8, true),
        Field::new("DSSTDTC", DataType::Utf8, true),
    ]));
    let ds = vec![
        RecordBatch::try_new(
            ds_schema,
            vec![
                text_column(vec![Some("S1"), Some("S1")]),
                text_column(vec![
                    Some("INFORMED CONSENT OBTAINED"),
                    Some("INFORMED CONSENT OBTAINED"),
                ]),
                text_column(vec![
                    Some("INFORMED CONSENT OBTAINED"),
                    Some("INFORMED CONSENT OBTAINED"),
                ]),
                text_column(vec![Some("2020-01-05"), Some("2020-01-10")]),
            ],
        )
        .unwrap(),
    ];
    let dm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("RFICDTC", DataType::Utf8, true),
    ]));
    let dm = |rficdtc| {
        vec![
            RecordBatch::try_new(
                dm_schema.clone(),
                vec![
                    text_column(vec![Some("S1")]),
                    text_column(vec![Some(rficdtc)]),
                ],
            )
            .unwrap(),
        ]
    };

    let submission = date_comparison_submission(&ds, &dm("2020-01-06"));
    let report = &submission.reports()[0];
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().row_in_batch, 0);
    let (_, matched) = findings[0].matched_origin().expect("a matched origin");
    assert_eq!(matched.row_in_batch, 0);
    let names: Vec<_> = findings[0]
        .values()
        .iter()
        .map(|value| value.name())
        .collect();
    assert_eq!(names, ["DSTERM", "RFICDTC", "DSSTDTC", "$min_ds_dsstdtc"]);
    assert_eq!(
        findings[0].values()[1].value(),
        &crate::OutputValue::Text("2020-01-06".to_string())
    );
    assert_eq!(
        findings[0].values()[3].value(),
        &crate::OutputValue::Text("2020-01-05".to_string())
    );

    let submission = date_comparison_submission(&ds, &dm("2020-01-05"));
    let report = &submission.reports()[0];
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

#[test]
fn composes_source_table_rows_with_grouped_date_extrema() {
    let ds_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("DSDECOD", DataType::Utf8, true),
        Field::new("DSSTDTC", DataType::Utf8, true),
    ]));
    let ds = vec![
        RecordBatch::try_new(
            ds_schema,
            vec![
                text_column(vec![Some("S1"), Some("S1")]),
                text_column(vec![
                    Some("INFORMED CONSENT OBTAINED"),
                    Some("INFORMED CONSENT OBTAINED"),
                ]),
                text_column(vec![Some("2020-01-05"), Some("2020-01-10")]),
            ],
        )
        .unwrap(),
    ];
    let dm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("RFICDTC", DataType::Utf8, true),
    ]));
    let dm = |rficdtc| {
        vec![
            RecordBatch::try_new(
                dm_schema.clone(),
                vec![
                    text_column(vec![Some("S1")]),
                    text_column(vec![Some(rficdtc)]),
                ],
            )
            .unwrap(),
        ]
    };

    let submission = date_extrema_rows_submission(&ds, &dm("2020-01-06"));
    let report = &submission.reports()[0];
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().row_in_batch, 0);
    let names: Vec<_> = findings[0]
        .values()
        .iter()
        .map(|value| value.name())
        .collect();
    assert_eq!(names, ["DSDECOD", "RFICDTC", "DSSTDTC", "$min_ds_dsstdtc"]);
    assert_eq!(
        findings[0].values()[1].value(),
        &crate::OutputValue::Text("2020-01-06".to_string())
    );
    assert_eq!(
        findings[0].values()[3].value(),
        &crate::OutputValue::Text("2020-01-05".to_string())
    );

    let submission = date_extrema_rows_submission(&ds, &dm("2020-01-05"));
    let report = &submission.reports()[0];
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
    assert!(report.record_findings().is_empty());
}

#[test]
fn matched_right_grouped_operation_projects_through_left_keys() {
    let yaml = &SYNTH_PIPE_DATE_COMPARISON.replacen("domain: DS", "domain: DM", 1);
    let rule = parse_rule(&yaml);
    let ds_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("DSTERM", DataType::Utf8, true),
        Field::new("DSDECOD", DataType::Utf8, true),
        Field::new("DSSTDTC", DataType::Utf8, true),
    ]));
    let ds = vec![
        RecordBatch::try_new(
            ds_schema,
            vec![
                text_column(vec![Some("S1"), Some("S1")]),
                text_column(vec![
                    Some("INFORMED CONSENT OBTAINED"),
                    Some("OTHER MILESTONE"),
                ]),
                text_column(vec![
                    Some("INFORMED CONSENT OBTAINED"),
                    Some("OTHER MILESTONE"),
                ]),
                text_column(vec![Some("2020-01-05"), Some("2020-01-04")]),
            ],
        )
        .unwrap(),
    ];
    let dm_schema = Arc::new(Schema::new(vec![
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("RFICDTC", DataType::Utf8, true),
        Field::new("DSSTDTC", DataType::Utf8, true),
    ]));
    // The target-side minimum would be 2020-01-04, so the first
    // row's equality guard would fail and the rule would pass. The
    // operation declares `domain: DM`, whose minimum is the row's
    // 2020-01-05; only the right-source reading raises the finding.
    let dm = vec![
        RecordBatch::try_new(
            dm_schema,
            vec![
                text_column(vec![Some("S1")]),
                text_column(vec![Some("2020-01-06")]),
                text_column(vec![Some("2020-01-05")]),
            ],
        )
        .unwrap(),
    ];
    let submission = ds_dm_submission(&rule, &ds, &dm);
    let report = &submission.reports()[0];
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    let names: Vec<_> = findings[0]
        .values()
        .iter()
        .map(|value| value.name())
        .collect();
    assert_eq!(names, ["DSTERM", "RFICDTC", "DSSTDTC", "$min_ds_dsstdtc"]);
    assert_eq!(
        findings[0].values()[3].value(),
        &crate::OutputValue::Text("2020-01-05".to_string())
    );
}

/// The synthetic fixture tables shaped small: the AE parent rows
/// carry a numeric `AESEQ` the qualifier link reads through
/// `IDVAR`/`IDVARVAL`, and the SUPP table declares `AETRTEM` for
/// the second row only.
fn supp_link_ae(rows: &[(i64, &str, &str, &str)]) -> Vec<RecordBatch> {
    let schema = Arc::new(Schema::new(vec![
        Field::new("STUDYID", DataType::Utf8, true),
        Field::new("DOMAIN", DataType::Utf8, true),
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("AESEQ", DataType::Int64, true),
        Field::new("AETERM", DataType::Utf8, true),
        Field::new("AESTDTC", DataType::Utf8, true),
    ]));
    vec![
        RecordBatch::try_new(
            schema,
            vec![
                text_column(rows.iter().map(|_| Some("CDISC-TEST")).collect()),
                text_column(rows.iter().map(|_| Some("AE")).collect()),
                text_column(rows.iter().map(|row| Some(row.1)).collect()),
                Arc::new(Int64Array::from(
                    rows.iter().map(|row| Some(row.0)).collect::<Vec<_>>(),
                )) as ArrayRef,
                text_column(rows.iter().map(|row| Some(row.2)).collect()),
                text_column(rows.iter().map(|row| Some(row.3)).collect()),
            ],
        )
        .unwrap(),
    ]
}

/// One SUPPAE batch: `(usubjid, idvar, idvarval, qnam, qval)` rows.
fn supp_link_suppae(rows: &[(&str, &str, &str, &str, &str)]) -> Vec<RecordBatch> {
    let schema = Arc::new(Schema::new(vec![
        Field::new("STUDYID", DataType::Utf8, true),
        Field::new("RDOMAIN", DataType::Utf8, true),
        Field::new("USUBJID", DataType::Utf8, true),
        Field::new("IDVAR", DataType::Utf8, true),
        Field::new("IDVARVAL", DataType::Utf8, true),
        Field::new("QNAM", DataType::Utf8, true),
        Field::new("QVAL", DataType::Utf8, true),
    ]));
    vec![
        RecordBatch::try_new(
            schema,
            vec![
                text_column(rows.iter().map(|_| Some("CDISC-TEST")).collect()),
                text_column(rows.iter().map(|_| Some("AE")).collect()),
                text_column(rows.iter().map(|row| Some(row.0)).collect()),
                text_column(rows.iter().map(|row| Some(row.1)).collect()),
                text_column(rows.iter().map(|row| Some(row.2)).collect()),
                text_column(rows.iter().map(|row| Some(row.3)).collect()),
                text_column(rows.iter().map(|row| Some(row.4)).collect()),
            ],
        )
        .unwrap(),
    ]
}

fn supp_link_submission(
    ae: &Vec<RecordBatch>,
    suppae: &Vec<RecordBatch>,
) -> crate::SubmissionReport {
    let rule = parse_rule(SYNTH_PIPE_SUPP_LINK);
    supp_link_submission_with_rule(&rule, ae, suppae)
}

fn supp_link_submission_with_rule(
    rule: &crate::rule::ir::TypedRule,
    ae: &Vec<RecordBatch>,
    suppae: &Vec<RecordBatch>,
) -> crate::SubmissionReport {
    let entries = [
        crate::DatasetEntry::new("ae.xpt")
            .with_domain("AE")
            .with_class("EVENTS"),
        crate::DatasetEntry::new("suppae.xpt")
            .with_name("SUPPAE")
            .with_kind(crate::DatasetKind::Supplemental)
            .with_parent_domain("AE"),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    evaluate_submission(
        rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            Ok::<_, std::convert::Infallible>(Some(match id {
                "ae.xpt" => ae.clone(),
                "suppae.xpt" => suppae.clone(),
                other => panic!("unexpected table fetch {other}"),
            }))
        },
    )
    .unwrap()
}

/// The decisive emptiness-fact shape the published rule does not
/// exercise: an `empty` leaf whose undeclared qualifier is the
/// violation-decisive input. Absence is definitive knowledge in
/// the pivot, so the leaf fails every row — the generic
/// missing-column scan would skip instead. The mirror `non_empty`
/// never fails.
#[test]
fn supp_undeclared_qualifier_binds_the_emptiness_fact() {
    let yaml = &SYNTH_PIPE_SUPP_LINK
            .replace(
                "    - any:\n      - name: AETRTEM\n        operator: not_exists\n      - name: AETRTEM  \n        operator: empty",
                "    - name: AETRTEM\n      operator: empty",
            )
            .replace("    - AETRTEM\n", "");
    let rule = parse_rule(&yaml);
    let ae = supp_link_ae(&[(1, "CDISC-TEST-001", "UPSET STOMACH", "2019-05-21")]);
    let suppae = supp_link_suppae(&[("CDISC-TEST-001", "AESEQ", "1", "AEDICTV", "MEDDRA 23.1")]);
    let submission = supp_link_submission_with_rule(&rule, &ae, &suppae);
    let report = &submission.reports()[0];
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(
        report.outcome(),
        Some(crate::CheckOutcome::Fail),
        "the emptiness fact must fail, not skip"
    );
    assert_eq!(report.record_findings().len(), 1);

    // `non_empty` on the undeclared qualifier never violates.
    let yaml = &SYNTH_PIPE_SUPP_LINK
            .replace(
                "    - any:\n      - name: AETRTEM\n        operator: not_exists\n      - name: AETRTEM  \n        operator: empty",
                "    - name: AETRTEM\n      operator: non_empty",
            )
            .replace("    - AETRTEM\n", "");
    let rule = parse_rule(&yaml);
    let submission = supp_link_submission_with_rule(&rule, &ae, &suppae);
    assert_eq!(
        submission.reports()[0].outcome(),
        Some(crate::CheckOutcome::Pass)
    );
}

/// A qualifier row without `IDVAR`/`IDVARVAL` links every parent
/// row of its subject; a row whose pair does not match the parent
/// cell never links.
#[test]
fn supp_subject_level_and_record_level_linking() {
    let ae = supp_link_ae(&[
        (1, "CDISC-TEST-001", "UPSET STOMACH", "2019-05-21"),
        (2, "CDISC-TEST-001", "UPSET STOMACH", "2019-05-21"),
        (18, "CDISC-TEST-002", "BACK PAIN", "2019-02-28"),
    ]);
    // Subject-level: no IDVAR pair — both subject-001 rows link.
    let suppae = supp_link_suppae(&[("CDISC-TEST-001", "", "", "AETRTEM", "Y")]);
    let submission = supp_link_submission(&ae, &suppae);
    let report = &submission.reports()[0];
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    // Only subject 002's row is unlinked and violates.
    let findings = report.record_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].origin().row_in_batch, 2);

    // Record-level with a non-matching IDVARVAL: AESEQ 3 links no
    // row, so every row violates.
    let suppae = supp_link_suppae(&[("CDISC-TEST-001", "AESEQ", "3", "AETRTEM", "Y")]);
    let submission = supp_link_submission(&ae, &suppae);
    assert_eq!(submission.reports()[0].record_findings().len(), 3);
}

/// A consumed name that is both a parent column and a declared
/// qualifier is an ambiguity error, and linked qualifier rows
/// carrying differing values report `ambiguous_supp_value`.
#[test]
fn supp_ambiguity_diagnostics() {
    let ae = supp_link_ae(&[(1, "CDISC-TEST-001", "UPSET STOMACH", "2019-05-21")]);
    // AESMIE is not a parent column here, but AETERM is: declare
    // AETERM as a qualifier and consume it — the rule already does.
    let suppae = supp_link_suppae(&[
        ("CDISC-TEST-001", "", "", "AETERM", "X"),
        ("CDISC-TEST-001", "", "", "AETRTEM", "Y"),
    ]);
    let submission = supp_link_submission(&ae, &suppae);
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert!(
        report
            .diagnostic()
            .expect("a diagnostic")
            .message
            .contains("AETERM"),
        "diagnostic: {:?}",
        report.diagnostic()
    );

    // Two rows link to the same parent row with differing QVALs.
    let suppae = supp_link_suppae(&[
        ("CDISC-TEST-001", "", "", "AETRTEM", "Y"),
        ("CDISC-TEST-001", "", "", "AETRTEM", "N"),
    ]);
    let submission = supp_link_submission(&ae, &suppae);
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "ambiguous_supp_value"
    );
}

/// One `VAR{i}` `Utf8` field per label; `None` leaves the `label`
/// metadata absent — mirroring the legacy harness in
/// `tests/submission_metadata.rs`.
fn variable_label_schema(labels: &[Option<&str>]) -> Arc<Schema> {
    Arc::new(Schema::new(
        labels
            .iter()
            .enumerate()
            .map(|(index, label)| {
                let field = Field::new(format!("VAR{index}"), DataType::Utf8, true);
                match label {
                    Some(label) => field.with_metadata(HashMap::from([(
                        "label".to_string(),
                        (*label).to_string(),
                    )])),
                    None => field,
                }
            })
            .collect::<Vec<_>>(),
    ))
}

fn never_load(_: &str) -> Result<Option<Vec<RecordBatch>>, std::convert::Infallible> {
    panic!("a metadata projection must not load a table")
}

fn select_metadata_report(submission: &crate::SubmissionReport) -> &RuleReport {
    submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "ae.xpt")
        .expect("the metadata target reported")
}

fn variable_metadata_submission(yaml: &str, schema: &Schema) -> crate::SubmissionReport {
    let rule = parse_rule(yaml);
    let entries = [crate::DatasetEntry::new("ae.xpt")
        .with_domain("AE")
        .with_class("EVENTS")
        .with_schema(schema)];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        never_load,
    )
    .unwrap()
}

/// A schema with `names` fields and optional `name`/`itemGroupOID`
/// schema metadata, mirroring the legacy Define metadata harness.
fn define_schema(names: &[&str], name: Option<&str>, oid: Option<&str>) -> Arc<Schema> {
    let mut metadata = HashMap::new();
    if let Some(name) = name {
        metadata.insert("name".to_string(), name.to_string());
    }
    if let Some(oid) = oid {
        metadata.insert("itemGroupOID".to_string(), oid.to_string());
    }
    Arc::new(
        Schema::new(
            names
                .iter()
                .map(|name| Field::new(*name, DataType::Utf8, true))
                .collect::<Vec<_>>(),
        )
        .with_metadata(metadata),
    )
}

/// A small Define-XML reference: one `ItemGroupDef` whose variables
/// carry the supplied `def:Origin` XML verbatim.
fn define_references(
    group: &str,
    variables: &[(&str, &str)],
) -> crate::reference::define_xml::ReferenceData {
    let item_refs = variables
        .iter()
        .enumerate()
        .map(|(index, (name, _))| {
            format!(
                "<ItemRef ItemOID=\"IT.{group}.{name}\" OrderNumber=\"{}\"/>",
                index + 1
            )
        })
        .collect::<String>();
    let item_defs = variables
            .iter()
            .map(|(name, origins)| {
                format!(
                    "<ItemDef OID=\"IT.{group}.{name}\" Name=\"{name}\"><Description><TranslatedText>{name} label</TranslatedText></Description>{origins}</ItemDef>"
                )
            })
            .collect::<String>();
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
             <ODM xmlns=\"http://www.cdisc.org/ns/odm/v1.3\" xmlns:def=\"http://www.cdisc.org/ns/def/v2.1\">\
             <Study OID=\"S1\"><MetaDataVersion OID=\"M1\" def:DefineVersion=\"2.1.0\">\
             <ItemGroupDef OID=\"IG.{group}\" Name=\"{group}\">{item_refs}</ItemGroupDef>\
             {item_defs}\
             </MetaDataVersion></Study></ODM>"
    );
    crate::reference::define_xml::ReferenceData::new().with_define(Arc::new(
        crate::DefineMetadata::from_xml(&xml, None, None, &Budget::default())
            .expect("the define fixture parses"),
    ))
}

fn define_entries_submission<'a>(
    yaml: &str,
    entries: &'a [crate::DatasetEntry<'a>],
    references: &crate::reference::define_xml::ReferenceData,
) -> crate::SubmissionReport {
    let rule = parse_rule(yaml);
    let inventory = crate::core::dataset::Inventory::from_entries(entries).unwrap();
    evaluate_submission(
        &rule,
        &inventory,
        references,
        &Budget::default(),
        never_load,
    )
    .unwrap()
}

/// A Define whose `DV`/`dv` group names collide under the
/// case-insensitive name resolution.
fn ambiguous_define_references() -> crate::reference::define_xml::ReferenceData {
    crate::reference::define_xml::ReferenceData::new().with_define(Arc::new(
            crate::DefineMetadata::from_xml(
                r#"<?xml version="1.0" encoding="UTF-8"?>
                <ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
                  <Study OID="S1"><MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
                    <ItemGroupDef OID="IG.DV" Name="DV">
                      <ItemRef ItemOID="IT.DV.DVTERM" OrderNumber="1"/>
                    </ItemGroupDef>
                    <ItemGroupDef OID="IG.DV2" Name="dv">
                      <ItemRef ItemOID="IT.DV2.DVTERM" OrderNumber="1"/>
                    </ItemGroupDef>
                    <ItemDef OID="IT.DV.DVTERM" Name="DVTERM"><def:Origin Type="Derived"/></ItemDef>
                    <ItemDef OID="IT.DV2.DVTERM" Name="DVTERM"><def:Origin Type="Derived"/></ItemDef>
                  </MetaDataVersion></Study>
                </ODM>"#,
                None,
                None,
                &Budget::default(),
            )
            .expect("the ambiguous define fixture parses"),
        ))
}

fn define_item_references(xml: &[u8]) -> crate::reference::define_xml::ReferenceData {
    let xml = corrected_define_xml(xml);
    crate::reference::define_xml::ReferenceData::new().with_define(Arc::new(
        crate::DefineMetadata::from_xml(&xml, None, None, &Budget::default())
            .expect("the define fixture parses"),
    ))
}

/// Mirrors the pinned input correction in `tools/published_inputs.py`:
/// the source XML remains read-only, while exactly the second
/// byte-identical `IT.DM.RACE` ItemDef is removed before parsing.
fn corrected_define_xml(raw: &[u8]) -> String {
    let xml = std::str::from_utf8(raw).expect("the define fixture is UTF-8");
    let open = "      <ItemDef OID=\"IT.DM.RACE\"";
    let close = "      </ItemDef>";
    let starts: Vec<usize> = xml.match_indices(open).map(|(start, _)| start).collect();
    if starts.len() != 2 {
        return xml.to_owned();
    }
    let blocks: Vec<(usize, usize, &str)> = starts
        .iter()
        .map(|start| {
            let close_start = xml[*start..]
                .find(close)
                .map(|offset| start + offset)
                .expect("the RACE ItemDef closes");
            let mut end = close_start + close.len();
            if xml[end..].starts_with("\r\n") {
                end += 2;
            } else if xml[end..].starts_with('\n') {
                end += 1;
            } else {
                panic!("the RACE ItemDef close is line-terminated");
            }
            (*start, end, &xml[*start..end])
        })
        .collect();
    assert_eq!(
        blocks[0].2, blocks[1].2,
        "the pinned RACE ItemDefs are byte-identical"
    );
    let (_, duplicate_end, _) = blocks[1];
    format!("{}{}", &xml[..blocks[1].0], &xml[duplicate_end..])
}

/// A small Define Item boundary fixture: `EMPTY` declares no
/// `ItemRef`s, `XY.DANGLE` references an undeclared codelist, and
/// `PLAIN` shares an ItemDef with no `CodeListRef` at all.
fn define_item_boundary_references() -> crate::reference::define_xml::ReferenceData {
    define_item_references(
            r#"<?xml version="1.0" encoding="UTF-8"?>
            <ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
              <Study OID="S1"><MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
                <ItemGroupDef OID="IG.EMPTY" Name="EMPTY"/>
                <ItemGroupDef OID="IG.XY" Name="XY">
                  <ItemRef ItemOID="IT.XY.DANGLE" OrderNumber="1"/>
                  <ItemRef ItemOID="IT.XY.PLAIN" OrderNumber="2"/>
                </ItemGroupDef>
                <ItemGroupDef OID="IG.PLAIN" Name="PLAIN">
                  <ItemRef ItemOID="IT.XY.PLAIN" OrderNumber="1"/>
                </ItemGroupDef>
                <ItemGroupDef OID="IG.CODED" Name="CODED">
                  <ItemRef ItemOID="IT.XY.CODED" OrderNumber="1"/>
                </ItemGroupDef>
                <ItemDef OID="IT.XY.DANGLE" Name="DANGLE">
                  <Description><TranslatedText>Dangling codelist</TranslatedText></Description>
                  <def:Origin Type="Collected"/>
                  <CodeListRef CodeListOID="CL.MISSING"/>
                </ItemDef>
                <ItemDef OID="IT.XY.PLAIN" Name="PLAIN">
                  <Description><TranslatedText>No codelist</TranslatedText></Description>
                  <def:Origin Type="Collected"/>
                </ItemDef>
                <ItemDef OID="IT.XY.CODED" Name="CODED">
                  <Description><TranslatedText>Coded codelist</TranslatedText></Description>
                  <def:Origin Type="Collected"/>
                  <CodeListRef CodeListOID="CL.CODED"/>
                </ItemDef>
                <CodeList OID="CL.CODED" Name="Coded" DataType="text">
                  <CodeListItem CodedValue="A" OrderNumber="1">
                    <Alias Context="nci:ExtCodeID" Name="C1"/>
                  </CodeListItem>
                  <EnumeratedItem CodedValue="B" OrderNumber="2">
                    <Alias Context="nci:ExtCodeID" Name="C2"/>
                  </EnumeratedItem>
                  <CodeListItem CodedValue="C" OrderNumber="3"/>
                </CodeList>
              </MetaDataVersion></Study>
            </ODM>"#
                .as_bytes(),
        )
}

fn define_item_rule_yaml(
    sensitivity: &str,
    operations: &str,
    outcome: &str,
    check: &str,
) -> String {
    format!(
        "Core:\n  Id: DEFINEITEMTEST\n  Version: \"1\"\n  Status: Draft\nDescription: a test rule\nExecutability: Fully Executable\nAuthorities:\n  - Organization: CDISC\nRule Type: Define Item Metadata Check\nSensitivity: {sensitivity}\nScope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n{operations}{outcome}Check:\n{check}"
    )
}

fn define_item_entry(file_id: &'static str, name: &'static str) -> crate::DatasetEntry<'static> {
    crate::DatasetEntry::new(file_id)
        .with_name(name)
        .with_domain(name)
}

/// A minimal Library/CT pair for the two published Define
/// Item+Library shapes: SV carries only the roles discriminated by
/// the synthetic fixture, while CM exists so `domain_is_custom` is false.
const DEFINE_ITEM_LIBRARY_IG_JSON: &str = r#"{
        "version": "3.4",
        "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
        "classes": [
            {"name": "Special Purpose", "ordinal": "1", "datasets": [
                {"name": "SV", "ordinal": "1", "datasetVariables": [
                    {"name": "STUDYID", "ordinal": "1", "role": "Identifier"},
                    {"name": "DOMAIN", "ordinal": "2", "role": "Identifier"},
                    {"name": "USUBJID", "ordinal": "3", "role": "Identifier"},
                    {"name": "VISITNUM", "ordinal": "4", "role": "Topic"},
                    {"name": "VISIT", "ordinal": "5", "role": "Synonym Qualifier"},
                    {"name": "SVSTDTC", "ordinal": "6", "role": "Timing"},
                    {"name": "SVENDTC", "ordinal": "7", "role": "Timing"},
                    {"name": "SVSTDY", "ordinal": "8", "role": "Timing"},
                    {"name": "SVENDY", "ordinal": "9", "role": "Timing"},
                    {"name": "SVUPDES", "ordinal": "10", "role": "Record Qualifier"}
                ]}
            ]},
            {"name": "Interventions", "ordinal": "2", "datasets": [
                {"name": "CM", "ordinal": "1", "datasetVariables": [
                    {"name": "DOMAIN", "ordinal": "1", "role": "Identifier"}
                ]}
            ]}
        ]
    }"#;

const DOMAIN_CT_JSON: &str = r#"{
        "version": "2024-09-27",
        "codelists": [{
            "conceptId": "C66734",
            "submissionValue": "DOMAIN",
            "terms": [{"conceptId": "C49568", "submissionValue": "CM"}]
        }]
    }"#;

fn reduced_define_item_library_references(
    xml: String,
) -> crate::reference::define_xml::ReferenceData {
    define_item_library_references(xml.as_bytes())
}

/// The SV portion of the synthetic fixture, preserving the
/// regression ItemRef order and the three discriminating roles. The
/// published XML itself is not parseable input: unrelated groups
/// contain dangling ItemRefs and the regression harness has no
/// correction for them.
fn reduced_sv_define(positive: bool) -> String {
    let (domain, svendy, svupdes) = if positive {
        ("Identifier", "Timing", "Record Qualifier")
    } else {
        ("Timing", "Record Qualifier", "Topic")
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
            <ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
              <Study OID="S1"><MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
                <ItemGroupDef OID="IG.SV" Name="SV" Domain="SV">
                  <ItemRef ItemOID="IT.SV.STUDYID" OrderNumber="1" Role="Identifier"/>
                  <ItemRef ItemOID="IT.SV.DOMAIN" OrderNumber="2" Role="{domain}"/>
                  <ItemRef ItemOID="IT.SV.USUBJID" OrderNumber="3" Role="Identifier"/>
                  <ItemRef ItemOID="IT.SV.VISITNUM" OrderNumber="4" Role="Topic"/>
                  <ItemRef ItemOID="IT.SV.VISIT" OrderNumber="5" Role="Synonym Qualifier"/>
                  <ItemRef ItemOID="IT.SV.SVSTDTC" OrderNumber="6" Role="Timing"/>
                  <ItemRef ItemOID="IT.SV.SVENDTC" OrderNumber="7" Role="Timing"/>
                  <ItemRef ItemOID="IT.SV.SVSTDY" OrderNumber="8" Role="Timing"/>
                  <ItemRef ItemOID="IT.SV.SVENDY" OrderNumber="9" Role="{svendy}"/>
                  <ItemRef ItemOID="IT.SV.SVUPDES" OrderNumber="10" Role="{svupdes}"/>
                </ItemGroupDef>
                <ItemDef OID="IT.SV.STUDYID" Name="STUDYID"/>
                <ItemDef OID="IT.SV.DOMAIN" Name="DOMAIN"/>
                <ItemDef OID="IT.SV.USUBJID" Name="USUBJID"/>
                <ItemDef OID="IT.SV.VISITNUM" Name="VISITNUM"/>
                <ItemDef OID="IT.SV.VISIT" Name="VISIT"/>
                <ItemDef OID="IT.SV.SVSTDTC" Name="SVSTDTC"/>
                <ItemDef OID="IT.SV.SVENDTC" Name="SVENDTC"/>
                <ItemDef OID="IT.SV.SVSTDY" Name="SVSTDY"/>
                <ItemDef OID="IT.SV.SVENDY" Name="SVENDY"/>
                <ItemDef OID="IT.SV.SVUPDES" Name="SVUPDES"/>
              </MetaDataVersion></Study>
            </ODM>"#
    )
}

/// The CM DOMAIN codelist portion of the synthetic fixture: negative uses
/// the unpublished `C00001`, positive the published
/// `C49568`, both under codelist C-code `C66734`.
fn reduced_cm_define(positive: bool) -> String {
    let code = if positive { "C49568" } else { "C00001" };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
            <ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
              <Study OID="S1"><MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
                <ItemGroupDef OID="IG.CM" Name="CM" Domain="CM">
                  <ItemRef ItemOID="IT.CM.STUDYID" OrderNumber="1" Role="Identifier"/>
                  <ItemRef ItemOID="IT.CM.DOMAIN" OrderNumber="2" Role="Identifier"/>
                </ItemGroupDef>
                <ItemDef OID="IT.CM.STUDYID" Name="STUDYID"/>
                <ItemDef OID="IT.CM.DOMAIN" Name="DOMAIN">
                  <CodeListRef CodeListOID="CL.DOMAIN_CM"/>
                </ItemDef>
                <CodeList OID="CL.DOMAIN_CM" Name="DOMAIN" DataType="text">
                  <CodeListItem CodedValue="CM" OrderNumber="1">
                    <Alias Context="nci:ExtCodeID" Name="{code}"/>
                  </CodeListItem>
                  <Alias Context="nci:ExtCodeID" Name="C66734"/>
                </CodeList>
              </MetaDataVersion></Study>
            </ODM>"#
    )
}

fn define_item_library() -> Arc<crate::LibraryMetadata> {
    Arc::new(
        crate::LibraryMetadata::from_json(
            "sdtmig",
            "3.4",
            DEFINE_ITEM_LIBRARY_IG_JSON,
            None,
            &Budget::default(),
        )
        .expect("the library fixture parses"),
    )
}

fn domain_ct() -> Arc<crate::CtMetadata> {
    Arc::new(
        crate::CtMetadata::from_json("sdtmct-2024-09-27", DOMAIN_CT_JSON, &Budget::default())
            .expect("the CT fixture parses"),
    )
}

fn define_item_library_references(xml: &[u8]) -> crate::reference::define_xml::ReferenceData {
    define_item_references(xml)
        .with_library(define_item_library())
        .with_ct_package(domain_ct())
        .expect("the CT package registers")
}

/// References and operation inputs resolve before projection:
/// missing Define/Library/domain are input failures, and a missing
/// CT body is reported at the CT operation declaration.
#[test]
fn define_item_library_missing_inputs_report_before_projection() {
    let yaml = SYNTH_PIPE_LIBRARY_CODELIST;
    let entries = [define_item_entry("cm.xpt", "CM")];
    let define = define_item_references(reduced_cm_define(false).as_bytes());

    let submission = define_entries_submission(
        yaml,
        &entries,
        &crate::reference::define_xml::ReferenceData::new(),
    );
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|diagnostic| diagnostic.code),
        Some("missing_define")
    );

    let submission = define_entries_submission(yaml, &entries, &define);
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|diagnostic| diagnostic.code),
        Some("missing_library")
    );

    let without_ct = define_item_references(reduced_cm_define(false).as_bytes())
        .with_library(define_item_library());
    let submission = define_entries_submission(yaml, &entries, &without_ct);
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_reference");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[1]"));

    let role_yaml = SYNTH_PIPE_ITEMREF_ORDER;
    let entry = crate::DatasetEntry::new("sv.xpt").with_name("SV");
    let entries = [entry];
    let references = define_item_references(reduced_sv_define(false).as_bytes())
        .with_library(define_item_library());
    let submission = define_entries_submission(role_yaml, &entries, &references);
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|diagnostic| diagnostic.code),
        Some("missing_attribute")
    );
}

/// Unsupported shapes are now alignment or fixed-projection
/// capabilities rather than producer names: grouped operations and
/// submitted-schema columns remain outside the ItemRef rowspace,
/// while list-valued membership binds by Arrow type in either
/// polarity.
#[test]
fn define_item_library_unadopted_shapes_are_unsupported() {
    let yaml = SYNTH_PIPE_LIBRARY_CODELIST;
    let entries = [define_item_entry("cm.xpt", "CM")];
    let references = reduced_define_item_library_references(reduced_cm_define(false));

    let mut count_yaml = yaml.replace(
            "  - ct_attribute: Term CCODE",
            "  - id: $count\n    operator: record_count\n    group: [USUBJID]\n  - ct_attribute: Term CCODE",
        );
    count_yaml = count_yaml.replace(
            "    - name: $domain_is_custom",
            "    - name: $count\n      operator: greater_than\n      value: 0\n    - name: $domain_is_custom",
        );
    assert_definition_diagnostic(&count_yaml, "unsupported_definition", "Operations[1]");

    let output_yaml = yaml.replace(
        "    - define_variable_codelist_coded_codes",
        "    - define_variable_codelist_coded_codes\n    - $domain_lib_ccode",
    );
    let submission = define_entries_submission(&output_yaml, &entries, &references);
    assert_eq!(submission.reports()[0].status(), ExecutionStatus::Succeeded);

    let column_yaml = yaml.replace("name: define_variable_ccode", "name: variable_name");
    let submission = define_entries_submission(&column_yaml, &entries, &references);
    assert_eq!(
        submission.reports()[0].status(),
        ExecutionStatus::Unsupported
    );

    let check_yaml = yaml.replace("operator: is_not_contained_by", "operator: is_contained_by");
    let submission = define_entries_submission(&check_yaml, &entries, &references);
    assert_eq!(
        submission.reports()[0].status(),
        ExecutionStatus::Succeeded,
        "positive membership on the list-valued codelist column: {:?}",
        submission.reports()[0].diagnostic()
    );

    let scalar_yaml = yaml.replace(
        "name: define_variable_codelist_coded_codes",
        "name: define_variable_name",
    );
    let submission = define_entries_submission(&scalar_yaml, &entries, &references);
    assert_eq!(
        submission.reports()[0].status(),
        ExecutionStatus::Succeeded,
        "scalar metadata columns consume operation collections generically"
    );
}

/// An empty direct `ItemRef` list projects zero rows: the shared
/// scan reports Skip rather than an input failure.
#[test]
fn define_item_empty_itemref_list_skips() {
    let yaml = define_item_rule_yaml(
        "Record",
        "",
        "Outcome:\n  Message: picked\n  Output Variables: [define_variable_name]\n",
        "  all:\n    - name: define_variable_name\n      operator: non_empty\n",
    );
    let entries = [define_item_entry("empty.xpt", "EMPTY")];
    let submission = define_entries_submission(&yaml, &entries, &define_item_boundary_references());
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "empty.xpt")
        .expect("the EMPTY target reported");
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Skip));
}

/// `Sensitivity: Dataset` folds the ItemRef projection of a
/// `Define Item Metadata Check` into one dataset finding: every
/// failing ItemRef row nests as a variable finding in stable
/// ItemRef order, carrying its Define provenance and typed output
/// values. The projection is schema-only — the panicking loader
/// inside `define_entries_submission` proves no table is read. A
/// check no row violates passes without a finding.
#[test]
fn define_item_dataset_sensitivity_collapses_rows_into_one_dataset_finding() {
    // The check expresses the violation condition: `non_empty`
    // holds for both XY ItemRef rows, so both nest inside the
    // dataset finding in ItemRef order.
    let outcome = "Outcome:\n  Message: picked\n  Output Variables: [define_variable_name]\n";
    let yaml = define_item_rule_yaml(
        "Dataset",
        "",
        outcome,
        "  all:\n    - name: define_variable_name\n      operator: non_empty\n",
    );
    let entries = [define_item_entry("xy.xpt", "XY")];
    let submission = define_entries_submission(&yaml, &entries, &define_item_boundary_references());
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "xy.xpt")
        .expect("the XY target reported");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    assert!(
        report.variable_findings().is_empty(),
        "the Dataset fold nests its variable findings inside the dataset finding"
    );
    let finding = report.dataset_finding().expect("one dataset finding");
    assert_eq!(finding.dataset_id(), "xy.xpt");
    assert_eq!(finding.message(), "picked");
    let findings = finding.variable_findings();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].variable_name(), "DANGLE");
    assert_eq!(findings[0].variable_order_number(), 1);
    assert_eq!(findings[1].variable_name(), "PLAIN");
    assert_eq!(findings[1].variable_order_number(), 2);
    let origin = findings[0].define_origin().expect("Define origin");
    assert_eq!(origin.item_group_oid(), "IG.XY");
    assert_eq!(origin.item_oid(), "IT.XY.DANGLE");
    let origin = findings[1].define_origin().expect("Define origin");
    assert_eq!(origin.item_group_oid(), "IG.XY");
    assert_eq!(origin.item_oid(), "IT.XY.PLAIN");
    assert_eq!(findings[0].values()[0].name(), "define_variable_name");
    assert_eq!(
        findings[0].values()[0].value(),
        &crate::OutputValue::Text("DANGLE".to_string())
    );
    assert_eq!(
        findings[1].values()[0].value(),
        &crate::OutputValue::Text("PLAIN".to_string())
    );

    // No row's name equals the literal, so the violation
    // condition never holds and the target passes.
    let passing = define_item_rule_yaml(
        "Dataset",
        "",
        outcome,
        "  all:\n    - name: define_variable_name\n      operator: equal_to\n      value: NONEXISTENT\n      value_is_literal: true\n",
    );
    let submission =
        define_entries_submission(&passing, &entries, &define_item_boundary_references());
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "xy.xpt")
        .expect("the XY target reported");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
    assert!(report.dataset_finding().is_none());
}

/// The Library-joined Define Item shape folds the same way at
/// `Sensitivity: Dataset`: the synthetic fixture with only the
/// sensitivity flipped keeps the ItemRef-ordered role-join
/// findings, nested inside the single dataset finding.
#[test]
fn define_item_library_dataset_sensitivity_collapses_rows_into_one_dataset_finding() {
    let yaml = &SYNTH_PIPE_ITEMREF_ORDER.replace("Sensitivity: Record", "Sensitivity: Dataset");
    let entries = [define_item_entry("sv.xpt", "SV")];
    let negative = reduced_define_item_library_references(reduced_sv_define(false));
    let submission = define_entries_submission(&yaml, &entries, &negative);
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "sv.xpt")
        .expect("the SV target reported");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    assert!(report.variable_findings().is_empty());
    let finding = report.dataset_finding().expect("one dataset finding");
    let findings = finding.variable_findings();
    assert_eq!(
        findings
            .iter()
            .map(|finding| finding.variable_name())
            .collect::<Vec<_>>(),
        ["DOMAIN", "SVENDY", "SVUPDES"]
    );
    assert_eq!(
        findings
            .iter()
            .map(|finding| finding.variable_order_number())
            .collect::<Vec<_>>(),
        [2, 9, 10]
    );
    assert_eq!(
        findings[0].values()[0].value(),
        &crate::OutputValue::Text("Timing".to_string())
    );
    assert_eq!(
        findings[0].values()[2].value(),
        &crate::OutputValue::Text("Identifier".to_string())
    );

    let positive = reduced_define_item_library_references(reduced_sv_define(true));
    let submission = define_entries_submission(&yaml, &entries, &positive);
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "sv.xpt")
        .expect("the SV target reported");
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
    assert!(report.dataset_finding().is_none());
}

/// Define resolution failures keep the shared Define diagnostics:
/// no reference is `missing_define`; a submission name with no
/// matching `ItemGroupDef` is `define_dataset_not_found`.
#[test]
fn define_item_missing_define_and_dataset_report_incomplete() {
    let yaml = define_item_rule_yaml(
        "Record",
        "",
        "Outcome:\n  Message: picked\n  Output Variables: [define_variable_name]\n",
        "  all:\n    - name: define_variable_name\n      operator: non_empty\n",
    );
    let entries = [define_item_entry("zz.xpt", "ZZ")];
    let submission = define_entries_submission(
        &yaml,
        &entries,
        &crate::reference::define_xml::ReferenceData::new(),
    );
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "zz.xpt")
        .expect("the ZZ target reported");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|diagnostic| &*diagnostic.code),
        Some("missing_define")
    );

    let submission = define_entries_submission(&yaml, &entries, &define_item_boundary_references());
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "zz.xpt")
        .expect("the ZZ target reported");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|diagnostic| &*diagnostic.code),
        Some("define_dataset_not_found")
    );
}

/// A dangling `CodeListRef` is harmless when no codelist column is
/// read; reading one in the Check or Outputs reports the ItemGroup,
/// ItemDef, and missing codelist OID before scanning.
#[test]
fn define_item_dangling_codelist_ref_is_read_dependent() {
    let outcome = "Outcome:\n  Message: picked\n  Output Variables: [define_variable_name]\n";
    let unread = define_item_rule_yaml(
        "Record",
        "",
        outcome,
        "  all:\n    - name: define_variable_name\n      operator: equal_to\n      value: DANGLE\n      value_is_literal: true\n",
    );
    let entries = [define_item_entry("xy.xpt", "XY")];
    let submission =
        define_entries_submission(&unread, &entries, &define_item_boundary_references());
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "xy.xpt")
        .expect("the XY target reported");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    let findings = report.variable_findings();
    assert_eq!(findings.len(), 1);
    let origin = findings[0].define_origin().expect("Define origin");
    assert_eq!(origin.item_group_oid(), "IG.XY");
    assert_eq!(origin.item_oid(), "IT.XY.DANGLE");

    for (check, output) in [
        (
            "  all:\n    - name: define_variable_codelist_coded_values\n      operator: non_empty\n",
            "define_variable_name",
        ),
        (
            "  all:\n    - name: define_variable_name\n      operator: non_empty\n",
            "define_variable_ccode",
        ),
        (
            "  all:\n    - name: define_variable_name\n      operator: non_empty\n",
            "define_variable_codelist_coded_codes",
        ),
    ] {
        let outcome = format!("Outcome:\n  Message: picked\n  Output Variables: [{output}]\n");
        let yaml = define_item_rule_yaml("Record", "", &outcome, check);
        let entries = [define_item_entry("xy.xpt", "XY")];
        let submission =
            define_entries_submission(&yaml, &entries, &define_item_boundary_references());
        let report = submission
            .reports()
            .iter()
            .find(|report| report.dataset_id() == "xy.xpt")
            .expect("the XY target reported");
        assert_eq!(report.status(), ExecutionStatus::Incomplete);
        let diagnostic = report.diagnostic().expect("a diagnostic");
        assert_eq!(diagnostic.code, "missing_reference");
        for token in ["IG.XY", "IT.XY.DANGLE", "CL.MISSING"] {
            assert!(
                diagnostic.message.contains(token),
                "the message must name {token}: {}",
                diagnostic.message
            );
        }
    }
}

/// An ItemDef with no `CodeListRef` projects a typed null for the
/// joined coded-values output rather than a missing-reference failure.
#[test]
fn define_item_missing_codelist_ref_projects_null() {
    let yaml = define_item_rule_yaml(
        "Record",
        "",
        "Outcome:\n  Message: picked\n  Output Variables: [define_variable_name, define_variable_codelist_coded_values]\n",
        "  all:\n    - name: define_variable_name\n      operator: equal_to\n      value: PLAIN\n      value_is_literal: true\n",
    );
    let entries = [define_item_entry("plain.xpt", "PLAIN")];
    let submission = define_entries_submission(&yaml, &entries, &define_item_boundary_references());
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "plain.xpt")
        .expect("the PLAIN target reported");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    let findings = report.variable_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].variable_order_number(), 1);
    let origin = findings[0].define_origin().expect("Define origin");
    assert_eq!(origin.item_group_oid(), "IG.PLAIN");
    assert_eq!(origin.item_oid(), "IT.XY.PLAIN");
    assert_eq!(findings[0].values()[1].value(), &crate::OutputValue::Null);
}

/// The codelist-code output keeps its list type and drops terms
/// without a C-code while preserving declaration order.
#[test]
fn define_item_codelist_coded_codes_output_is_a_string_list() {
    let yaml = define_item_rule_yaml(
        "Record",
        "",
        "Outcome:\n  Message: picked\n  Output Variables: [define_variable_name, define_variable_codelist_coded_codes]\n",
        "  all:\n    - name: define_variable_name\n      operator: equal_to\n      value: CODED\n      value_is_literal: true\n",
    );
    let entries = [define_item_entry("coded.xpt", "CODED")];
    let submission = define_entries_submission(&yaml, &entries, &define_item_boundary_references());
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "coded.xpt")
        .expect("the CODED target reported");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    let finding = &report.variable_findings()[0];
    let crate::OutputValue::StringList(codes) = finding.values()[1].value() else {
        panic!("the codelist-code output is a string list");
    };
    assert_eq!(codes.values(), &["C1".to_string(), "C2".to_string()]);
}

/// A submitted-schema metadata column is not part of the Define
/// Item projection vocabulary: `variable_name` in the Check is an
/// unsupported Check shape, not a missing input.
#[test]
fn define_item_submitted_schema_column_is_unsupported() {
    let yaml = define_item_rule_yaml(
        "Record",
        "",
        "Outcome:\n  Message: picked\n  Output Variables: [define_variable_name]\n",
        "  all:\n    - name: variable_name\n      operator: non_empty\n",
    );
    let entries = [define_item_entry("plain.xpt", "PLAIN")];
    let submission = define_entries_submission(&yaml, &entries, &define_item_boundary_references());
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "plain.xpt")
        .expect("the PLAIN target reported");
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(
        report.diagnostic().and_then(|d| d.path.as_deref()),
        Some("Check")
    );
}

/// Output Variables use the same fixed projection vocabulary: a
/// submitted-schema metadata name is a definition error before
/// any evaluation — the Define Item projection never carries it,
/// so the validator rejects the output rather than reporting an
/// evaluation-time projection mismatch.
#[test]
fn define_item_submitted_schema_output_is_a_definition_error() {
    let yaml = define_item_rule_yaml(
        "Record",
        "",
        "Outcome:\n  Message: picked\n  Output Variables: [variable_name]\n",
        "  all:\n    - name: define_variable_name\n      operator: non_empty\n",
    );
    let load = crate::rule::yaml::parse_typed_rule(&yaml).unwrap_or_else(|reject| {
        panic!(
            "the yaml parses: {} at {:?}",
            reject.reason.message, reject.reason.path
        )
    });
    let diagnostic = load
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "invalid_definition")
        .expect("the output is rejected at definition time");
    assert_eq!(diagnostic.path, "Outcome.Output Variables[0]");
}

/// A whole-table leaf is outside the row-wise Define Item slice
/// even when it names a projection column.
#[test]
fn define_item_table_wide_leaf_is_unsupported() {
    let yaml = define_item_rule_yaml(
        "Record",
        "",
        "Outcome:\n  Message: picked\n  Output Variables: [define_variable_name]\n",
        "  all:\n    - name: define_variable_name\n      operator: has_same_values\n",
    );
    let entries = [define_item_entry("plain.xpt", "PLAIN")];
    let submission = define_entries_submission(&yaml, &entries, &define_item_boundary_references());
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "plain.xpt")
        .expect("the PLAIN target reported");
    assert_eq!(report.status(), ExecutionStatus::Unsupported);
    assert_eq!(
        report.diagnostic().and_then(|d| d.path.as_deref()),
        Some("Check")
    );
}

/// The adopted Define Item slice stays narrow: a grouped count
/// cannot align its grain to ItemRef rows, at either record or
/// dataset sensitivity.
#[test]
fn define_item_grouped_count_cannot_align_to_itemrefs() {
    for sensitivity in ["Record", "Dataset"] {
        let yaml = define_item_rule_yaml(
            sensitivity,
            "Operations:
  - id: $count
    operator: record_count
    group: [USUBJID]
",
            "Outcome:
  Message: picked
  Output Variables: [define_variable_name]
",
            "  all:
    - name: $count
      operator: greater_than
      value: 0
",
        );
        assert_definition_diagnostic(&yaml, "unsupported_definition", "Operations[0]");
    }
}

/// the fixture's Scope gates before the Define reference is
/// consulted: an out-of-scope entry does not report `missing_define`.
#[test]
fn define_item_scope_gates_before_define_resolution() {
    let yaml = SYNTH_PIPE_DEFINE_ITEM_SCOPE;
    let entries = [crate::DatasetEntry::new("lb.xpt")
        .with_name("LB")
        .with_domain("LB")
        .with_class("FINDINGS")];
    let submission = define_entries_submission(
        yaml,
        &entries,
        &crate::reference::define_xml::ReferenceData::new(),
    );
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "lb.xpt")
        .expect("the LB target reported");
    assert_eq!(
        report.diagnostic().map(|diagnostic| &*diagnostic.code),
        Some("out_of_scope")
    );
}

/// An output outside the joined metadata projection is a definition
/// diagnostic at the YAML boundary.
#[test]
fn define_variable_metadata_unknown_output_is_a_definition_error() {
    let yaml = &SYNTH_PIPE_DEFINE_ORIGIN.replacen(
        "    - define_variable_origin_type\n",
        "    - define_variable_origin_type\n    - not_a_metadata_column\n",
        1,
    );
    assert_definition_diagnostic(&yaml, "invalid_definition", "Outcome.Output Variables[2]");
}

/// Define resolution failures keep the legacy diagnostic vocabulary
/// and happen without touching the batch loader; an explicit or
/// schema `itemGroupOID` resolves by OID alone.
#[test]
fn define_variable_metadata_resolution_diagnostics_match_legacy() {
    let yaml = SYNTH_PIPE_DEFINE_ORIGIN;
    fn dv_report(submission: &crate::SubmissionReport) -> &RuleReport {
        submission
            .reports()
            .iter()
            .find(|report| report.dataset_id() == "dv.xpt")
            .expect("the DV target reported")
    }
    let valid_references = define_references("DV", &[("DVTERM", "<def:Origin Type=\"Derived\"/>")]);

    // No Define reference at all.
    let schema = define_schema(&["DVTERM"], Some("DV"), None);
    let entries = [crate::DatasetEntry::new("dv.xpt")
        .with_domain("DV")
        .with_class("EVENTS")
        .with_schema(&schema)];
    let submission = define_entries_submission(
        yaml,
        &entries,
        &crate::reference::define_xml::ReferenceData::new(),
    );
    let report = dv_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_define");
    assert_eq!(diagnostic.path, None);

    // Name resolution found no ItemGroupDef.
    let unknown_schema = define_schema(&["DVTERM"], Some("XX"), None);
    let entries = [crate::DatasetEntry::new("dv.xpt")
        .with_domain("DV")
        .with_class("EVENTS")
        .with_schema(&unknown_schema)];
    let submission = define_entries_submission(yaml, &entries, &valid_references);
    let report = dv_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "define_dataset_not_found"
    );

    // Case-insensitive name resolution can be ambiguous.
    let entries = [crate::DatasetEntry::new("dv.xpt")
        .with_domain("DV")
        .with_class("EVENTS")
        .with_schema(&schema)];
    let submission = define_entries_submission(yaml, &entries, &ambiguous_define_references());
    let report = dv_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "ambiguous_define_dataset"
    );

    // A schema OID resolves alone: no submission name is needed.
    let oid_schema = define_schema(&["DVTERM"], None, Some("IG.DV"));
    let entries = [crate::DatasetEntry::new("dv.xpt")
        .with_domain("DV")
        .with_class("EVENTS")
        .with_schema(&oid_schema)];
    let submission = define_entries_submission(yaml, &entries, &valid_references);
    let report = dv_report(&submission);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));

    // A wrong explicit OID does not fall back to the matching name.
    let entries = [crate::DatasetEntry::new("dv.xpt")
        .with_domain("DV")
        .with_class("EVENTS")
        .with_schema(&schema)
        .with_item_group_oid("IG.MISSING")];
    let submission = define_entries_submission(yaml, &entries, &valid_references);
    let report = dv_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "define_dataset_not_found"
    );

    // Explicit and schema OIDs conflict before projection.
    let entries = [crate::DatasetEntry::new("dv.xpt")
        .with_domain("DV")
        .with_class("EVENTS")
        .with_schema(&oid_schema)
        .with_item_group_oid("IG.ALT")];
    let submission = define_entries_submission(yaml, &entries, &valid_references);
    let report = dv_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Error);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "metadata_mismatch");
    assert_eq!(diagnostic.path, None);

    // With the OID resolution satisfied, the variable projection
    // itself still requires the borrowed schema.
    let entries = [crate::DatasetEntry::new("dv.xpt")
        .with_domain("DV")
        .with_class("EVENTS")
        .with_item_group_oid("IG.DV")];
    let submission = define_entries_submission(yaml, &entries, &valid_references);
    let report = dv_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_schema");
    assert_eq!(diagnostic.path, None);

    // A schema with no fields is a typed zero-row projection.
    let empty_schema = define_schema(&[], None, Some("IG.DV"));
    let entries = [crate::DatasetEntry::new("dv.xpt")
        .with_domain("DV")
        .with_class("EVENTS")
        .with_schema(&empty_schema)];
    let submission = define_entries_submission(yaml, &entries, &valid_references);
    let report = dv_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Skip));
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "empty_input"
    );

    // A supplied-but-empty OID is invalid input, not absence.
    let entries = [crate::DatasetEntry::new("dv.xpt")
        .with_domain("DV")
        .with_class("EVENTS")
        .with_item_group_oid("")];
    let submission = define_entries_submission(yaml, &entries, &valid_references);
    let report = dv_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().expect("a diagnostic").code,
        "invalid_item_group_oid"
    );
}

fn three_way_references(
    suppress_missing: bool,
    abs_collected: bool,
) -> crate::reference::define_xml::ReferenceData {
    let missing_has_no_data = suppress_missing
        .then_some(" def:HasNoData=\"Yes\"")
        .unwrap_or("");
    let abs_origin = if abs_collected {
        "Collected"
    } else {
        "PreAssigned"
    };
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
             <ODM xmlns=\"http://www.cdisc.org/ns/odm/v1.3\" xmlns:def=\"http://www.cdisc.org/ns/def/v2.1\">\
             <Study OID=\"S1\"><MetaDataVersion OID=\"M1\" def:DefineVersion=\"2.1.0\">\
             <ItemGroupDef OID=\"IG.LB\" Name=\"LB\">\
             <ItemRef ItemOID=\"IT.LB.VISITNUM\" OrderNumber=\"1\"/>\
             <ItemRef ItemOID=\"IT.LB.LBEMP\" OrderNumber=\"2\"/>\
             <ItemRef ItemOID=\"IT.LB.LBVAL\" OrderNumber=\"3\"/>\
             <ItemRef ItemOID=\"IT.LB.LBTIM\" OrderNumber=\"4\" Role=\"Timing\"{missing_has_no_data}/>\
             <ItemRef ItemOID=\"IT.LB.LBABS\" OrderNumber=\"5\"{missing_has_no_data}/>\
             <ItemRef ItemOID=\"IT.LB.LBNO\" OrderNumber=\"6\" def:HasNoData=\"Yes\"/>\
             </ItemGroupDef>\
             <ItemDef OID=\"IT.LB.VISITNUM\" Name=\"VISITNUM\"><def:Origin Type=\"Collected\"/></ItemDef>\
             <ItemDef OID=\"IT.LB.LBEMP\" Name=\"LBEMP\"><def:Origin Type=\"Collected\"/></ItemDef>\
             <ItemDef OID=\"IT.LB.LBVAL\" Name=\"LBVAL\"><def:Origin Type=\"Collected\"/></ItemDef>\
             <ItemDef OID=\"IT.LB.LBTIM\" Name=\"LBTIM\"><def:Origin Type=\"Collected\"/></ItemDef>\
             <ItemDef OID=\"IT.LB.LBABS\" Name=\"LBABS\"><def:Origin Type=\"{abs_origin}\"/></ItemDef>\
             <ItemDef OID=\"IT.LB.LBNO\" Name=\"LBNO\"><def:Origin Type=\"PreAssigned\"/></ItemDef>\
             </MetaDataVersion></Study></ODM>"
    );
    let library = r#"{
            "version": "3.4",
            "_links": {
                "self": {"href": "/mdr/sdtmig/3-4"},
                "model": {"href": "/mdr/sdtm/2-0"}
            },
            "classes": [{
                "name": "Findings",
                "ordinal": "1",
                "datasets": [{
                    "name": "LB",
                    "ordinal": "1",
                    "datasetVariables": [
                        {"name": "VISITNUM", "ordinal": "1", "simpleDatatype": "Num", "core": "Req", "role": "Topic"},
                        {"name": "LBEMP", "ordinal": "2", "simpleDatatype": "Char", "core": "Perm"},
                        {"name": "LBVAL", "ordinal": "3", "simpleDatatype": "Char", "core": "Perm"},
                        {"name": "LBTIM", "ordinal": "4", "simpleDatatype": "Char", "core": "Exp", "role": "Timing"},
                        {"name": "LBABS", "ordinal": "5", "simpleDatatype": "Char", "core": "Perm"},
                        {"name": "LBNO", "ordinal": "6", "simpleDatatype": "Char", "core": "Perm"}
                    ]
                }]
            }]
        }"#;
    crate::reference::define_xml::ReferenceData::new()
        .with_define(Arc::new(
            crate::DefineMetadata::from_xml(&xml, None, None, &Budget::default())
                .expect("the three-way define fixture parses"),
        ))
        .with_library(Arc::new(
            crate::LibraryMetadata::from_json("sdtmig", "3.4", library, None, &Budget::default())
                .expect("the three-way library fixture parses"),
        ))
}

fn three_way_schema() -> Arc<Schema> {
    Arc::new(Schema::new(vec![
        Field::new("VISITNUM", DataType::Utf8, true),
        Field::new("LBEMP", DataType::Utf8, true),
        Field::new("LBVAL", DataType::Utf8, true),
    ]))
}

fn three_way_submission(
    yaml: &str,
    schema: &Arc<Schema>,
    batch: Option<RecordBatch>,
    references: &crate::reference::define_xml::ReferenceData,
) -> (crate::SubmissionReport, usize) {
    let entries = [crate::DatasetEntry::new("lb.xpt")
        .with_name("LB")
        .with_domain("LB")
        .with_class("FINDINGS")
        .with_schema(schema)];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let rule = parse_rule(yaml);
    let loads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed_loads = loads.clone();
    let submission = evaluate_submission(
        &rule,
        &inventory,
        references,
        &Budget::default(),
        move |_| -> Result<Option<Vec<RecordBatch>>, std::convert::Infallible> {
            observed_loads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(batch.clone().map(|batch| vec![batch]))
        },
    )
    .unwrap();
    (submission, loads.load(std::sync::atomic::Ordering::Relaxed))
}

fn lb_report(submission: &crate::SubmissionReport) -> &RuleReport {
    submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "lb.xpt")
        .expect("the LB target reported")
}

#[test]
fn absent_collected_variable_does_not_load_table() {
    let yaml = SYNTH_PIPE_COLLECTED_JOIN;
    let schema = three_way_schema();
    let (submission, loads) =
        three_way_submission(yaml, &schema, None, &three_way_references(false, true));
    let report = lb_report(&submission);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    assert_eq!(loads, 0);
    let findings = report.variable_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].variable_name(), "LBABS");
    assert_eq!(findings[0].variable_order_number(), 5);
    let values: Vec<&crate::OutputValue> = findings[0]
        .values()
        .iter()
        .map(|value| value.value())
        .collect();
    assert_eq!(
        values,
        [
            &crate::OutputValue::Text("LBABS".into()),
            &crate::OutputValue::Text("Perm".into()),
            &crate::OutputValue::Boolean(true),
            &crate::OutputValue::Null,
        ]
    );

    let (submission, loads) =
        three_way_submission(yaml, &schema, None, &three_way_references(false, false));
    assert_eq!(
        lb_report(&submission).outcome(),
        Some(crate::CheckOutcome::Pass)
    );
    assert_eq!(loads, 0);
}

#[test]
fn three_way_empty_input_and_output_only_need_table() {
    let yaml = SYNTH_PIPE_THREE_WAY;
    let schema = three_way_schema();
    let (submission, loads) =
        three_way_submission(yaml, &schema, None, &three_way_references(false, true));
    let report = lb_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|diagnostic| &*diagnostic.code),
        Some("missing_input")
    );
    assert_eq!(loads, 1);

    let output_only = &SYNTH_PIPE_COLLECTED_JOIN.replacen(
        "    - variable_name\nRule Type:",
        "    - variable_name\n    - variable_is_empty\nRule Type:",
        1,
    );
    let (submission, loads) = three_way_submission(
        &output_only,
        &schema,
        None,
        &three_way_references(false, true),
    );
    let report = lb_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|diagnostic| &*diagnostic.code),
        Some("missing_input")
    );
    assert_eq!(loads, 1);
}

#[test]
fn three_way_missing_references_report_before_loader() {
    let yaml = SYNTH_PIPE_THREE_WAY;
    let schema = three_way_schema();
    let (submission, loads) = three_way_submission(
        yaml,
        &schema,
        None,
        &crate::reference::define_xml::ReferenceData::new(),
    );
    let report = lb_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|diagnostic| &*diagnostic.code),
        Some("missing_define")
    );
    assert_eq!(loads, 0);

    let define_only = define_references("LB", &[("LBEMP", "<def:Origin Type=\"Collected\"/>")]);
    let (submission, loads) = three_way_submission(yaml, &schema, None, &define_only);
    let report = lb_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|diagnostic| &*diagnostic.code),
        Some("missing_library")
    );
    assert_eq!(loads, 0);
}

#[test]
fn three_way_dataset_collapse_and_inert_record_grouping() {
    let yaml =
        &SYNTH_PIPE_COLLECTED_JOIN.replacen("Sensitivity: Record", "Sensitivity: Dataset", 1);
    let schema = three_way_schema();
    let (submission, loads) =
        three_way_submission(&yaml, &schema, None, &three_way_references(false, true));
    let report = lb_report(&submission);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    assert_eq!(loads, 0);
    let finding = report.dataset_finding().expect("a Dataset finding");
    let names: Vec<&str> = finding
        .variable_findings()
        .iter()
        .map(|finding| finding.variable_name())
        .collect();
    assert_eq!(names, ["LBABS"]);

    let yaml = &SYNTH_PIPE_COLLECTED_JOIN.replacen(
        "Sensitivity: Record",
        "Sensitivity: Record\nGrouping_Variables:\n  - variable_name",
        1,
    );
    let (submission, loads) =
        three_way_submission(&yaml, &schema, None, &three_way_references(false, true));
    let report = lb_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    assert_eq!(
        report
            .variable_findings()
            .iter()
            .map(|finding| finding.variable_name())
            .collect::<Vec<_>>(),
        ["LBABS"]
    );
    assert_eq!(loads, 0);
}

#[test]
fn three_way_internal_projection_columns_are_not_outputs() {
    let yaml =
        &SYNTH_PIPE_COLLECTED_JOIN.replacen("    - variable_name", "    - __variable_identity", 1);
    assert_definition_diagnostic(&yaml, "invalid_definition", "Outcome.Output Variables[3]");
}

/// A small real-shaped SDTMIG/model pair for the Library variable
/// projection: EC labels and LB dtypes, plus the Findings `--SEQ`
/// wildcard used by custom-domain lookups.
const LIBRARY_IG_JSON: &str = r#"{
        "version": "3.4",
        "_links": {
            "self": {"href": "/mdr/sdtmig/3-4"},
            "model": {"href": "/mdr/sdtm/2-0"}
        },
        "classes": [
            {
                "name": "Interventions",
                "ordinal": "1",
                "datasets": [
                    {
                        "name": "EC",
                        "ordinal": "1",
                        "datasetVariables": [
                            {"name": "ECDOSE", "ordinal": "1", "label": "Dose", "simpleDatatype": "Num"},
                            {"name": "ECROUTE", "ordinal": "2", "label": "Route of Administration", "simpleDatatype": "Char"}
                        ]
                    }
                ]
            },
            {
                "name": "Findings",
                "ordinal": "2",
                "datasets": [
                    {
                        "name": "LB",
                        "ordinal": "1",
                        "datasetVariables": [
                            {"name": "VISITNUM", "ordinal": "1", "label": "Visit Number", "simpleDatatype": "Num"},
                            {"name": "VISITDY", "ordinal": "2", "label": "Planned Study Day of Visit", "simpleDatatype": "Num"}
                        ]
                    }
                ]
            }
        ]
    }"#;

const LIBRARY_MODEL_JSON: &str = r#"{
        "version": "2.0",
        "_links": {"self": {"href": "/mdr/sdtm/2-0"}},
        "classes": [
            {
                "name": "Findings",
                "ordinal": "1",
                "classVariables": [
                    {"name": "--SEQ", "ordinal": "1", "label": "Sequence Number", "simpleDatatype": "Num"}
                ]
            }
        ]
    }"#;

fn library_references() -> crate::reference::define_xml::ReferenceData {
    let library = Arc::new(
        crate::LibraryMetadata::from_json(
            "sdtmig",
            "3.4",
            LIBRARY_IG_JSON,
            Some(LIBRARY_MODEL_JSON),
            &Budget::default(),
        )
        .expect("the library fixture parses"),
    );
    crate::reference::define_xml::ReferenceData::new().with_library(library)
}

fn library_schema(fields: &[(&str, DataType, Option<&str>)]) -> Arc<Schema> {
    Arc::new(Schema::new(
        fields
            .iter()
            .map(|(name, data_type, label)| {
                let field = Field::new(*name, data_type.clone(), true);
                match label {
                    Some(label) => field.with_metadata(HashMap::from([(
                        "label".to_string(),
                        (*label).to_string(),
                    )])),
                    None => field,
                }
            })
            .collect::<Vec<_>>(),
    ))
}

fn library_metadata_submission(
    yaml: &str,
    file_id: &'static str,
    domain: &'static str,
    class: &'static str,
    schema: &Schema,
) -> crate::SubmissionReport {
    let rule = parse_rule(yaml);
    let entries = [crate::DatasetEntry::new(file_id)
        .with_domain(domain)
        .with_class(class)
        .with_schema(schema)];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    evaluate_submission(
        &rule,
        &inventory,
        &library_references(),
        &Budget::default(),
        never_load,
    )
    .unwrap()
}

#[test]
fn library_variable_membership_composes_with_model_column_order() {
    let yaml = r#"
Authorities:
  - Organization: CDISC
    Standards: []
Core: {Id: CORE-999999, Status: Published, Version: '1'}
Description: library variable membership probe
Executability: Fully Executable
Rule Type: Variable Metadata Check against Library Metadata
Sensitivity: Record
Scope:
  Classes: {Include: [FINDINGS]}
  Domains: {Include: [ALL]}
Operations:
  - {id: $allowed, operator: get_model_column_order}
Check:
  all:
    - {name: variable_name, operator: is_not_contained_by, value: $allowed}
Outcome:
  Message: unexpected variable
  Output Variables: [variable_name]
"#;
    let schema = library_schema(&[
        ("LBSEQ", DataType::Float64, None),
        ("VSTRT", DataType::Utf8, None),
    ]);
    let submission = library_metadata_submission(yaml, "lb.xpt", "LB", "FINDINGS", &schema);
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "lb.xpt")
        .expect("the LB target reported");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let findings = report.variable_findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].variable_name(), "VSTRT");
    assert_eq!(findings[0].variable_order_number(), 2);
    assert_eq!(
        findings[0].values()[0].value(),
        &crate::OutputValue::Text("VSTRT".to_string())
    );

    let schema = library_schema(&[("LBSEQ", DataType::Float64, None)]);
    let submission = library_metadata_submission(yaml, "lb.xpt", "LB", "FINDINGS", &schema);
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "lb.xpt")
        .expect("the LB target reported");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
    assert!(report.variable_findings().is_empty());
}

/// Library-joined projections report missing inputs before any
/// loader access: the Library reference itself, the target domain,
/// and the borrowed schema.
#[test]
fn library_variable_metadata_reports_missing_inputs() {
    let yaml = SYNTH_PIPE_DTYPE_JOIN;
    let schema = library_schema(&[("VISITNUM", DataType::Float64, None)]);
    let evaluate = |entries: &[crate::DatasetEntry<'_>],
                    references: &crate::reference::define_xml::ReferenceData| {
        let rule = parse_rule(yaml);
        let inventory = crate::core::dataset::Inventory::from_entries(entries).unwrap();
        evaluate_submission(
            &rule,
            &inventory,
            references,
            &Budget::default(),
            never_load,
        )
        .unwrap()
    };

    let entries = [crate::DatasetEntry::new("lb.xpt")
        .with_domain("LB")
        .with_class("Findings")
        .with_schema(&schema)];
    let submission = evaluate(
        &entries,
        &crate::reference::define_xml::ReferenceData::new(),
    );
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "lb.xpt")
        .expect("the LB target reported");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_library");
    assert_eq!(diagnostic.path, None);

    let entries = [crate::DatasetEntry::new("lb.xpt")
        .with_class("Findings")
        .with_schema(&schema)];
    let submission = evaluate(&entries, &library_references());
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "lb.xpt")
        .expect("the LB target reported");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_attribute");
    assert_eq!(diagnostic.path, None);

    let entries = [crate::DatasetEntry::new("lb.xpt")
        .with_domain("LB")
        .with_class("Findings")];
    let submission = evaluate(&entries, &library_references());
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "lb.xpt")
        .expect("the LB target reported");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_schema");
    assert_eq!(diagnostic.path, None);
}

/// The synthetic fixture: a supplemental dataset name longer than
/// eight characters fails and projects its uppercased metadata
/// value; a short name passes. Neither case touches the loader.
#[test]
fn dataset_metadata_name_length_projects_the_name() {
    let yaml = SYNTH_PIPE_NAME_LENGTH;
    let evaluate = |name: &'static str| {
        let rule = parse_rule(yaml);
        let entries = [crate::DatasetEntry::new("supp.xpt")
            .with_name(name)
            .with_kind(crate::DatasetKind::Supplemental)
            .with_parent_domain("LB")];
        let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
        evaluate_submission(
            &rule,
            &inventory,
            &crate::reference::define_xml::ReferenceData::new(),
            &Budget::default(),
            never_load,
        )
        .unwrap()
    };

    let failing = evaluate("supplbxyz");
    let report = failing
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "supp.xpt")
        .expect("the supplemental target reported");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a Dataset finding");
    let output = finding
        .scalar_values()
        .iter()
        .find(|value| value.name() == "dataset_name")
        .expect("the dataset_name output");
    assert_eq!(
        output.value(),
        &crate::OutputValue::Text("SUPPLBXYZ".to_string())
    );

    let passing = evaluate("supplb");
    let report = passing
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "supp.xpt")
        .expect("the supplemental target reported");
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
}

/// The synthetic fixture: `extract_metadata` feeds the scalar
/// dataset-size comparison and output without loading table rows.
#[test]
fn dataset_size_operation_projects_the_scalar() {
    let yaml = SYNTH_PIPE_DATASET_SIZE;
    let evaluate = |size: i64| {
        let rule = parse_rule(yaml);
        let entries = [crate::DatasetEntry::new("ae.xpt").with_file_size(size)];
        let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
        evaluate_submission(
            &rule,
            &inventory,
            &crate::reference::define_xml::ReferenceData::new(),
            &Budget::default(),
            never_load,
        )
        .unwrap()
    };

    let over = evaluate(5368709121);
    let report = over
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "ae.xpt")
        .expect("the target reported");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a Dataset finding");
    let output = finding
        .scalar_values()
        .iter()
        .find(|value| value.name() == "$dataset_size")
        .expect("the dataset-size output");
    assert_eq!(output.value(), &crate::OutputValue::Int64(5368709121));

    let at_boundary = evaluate(5368709120);
    let report = at_boundary
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "ae.xpt")
        .expect("the target reported");
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
}

/// The synthetic fixture: the split-FA suffix must be the name of
/// a submitted dataset. The `$id` output keeps submission order.
#[test]
fn dataset_names_feed_affix_membership_and_output() {
    let yaml = SYNTH_PIPE_DATASET_NAMES;
    let evaluate = |target_name: &'static str| {
        let rule = parse_rule(yaml);
        let entries = [
            crate::DatasetEntry::new("dm.xpt").with_name("dm"),
            crate::DatasetEntry::new("fa.xpt")
                .with_name(target_name)
                .with_kind(crate::DatasetKind::Split),
        ];
        let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
        evaluate_submission(
            &rule,
            &inventory,
            &crate::reference::define_xml::ReferenceData::new(),
            &Budget::default(),
            never_load,
        )
        .unwrap()
    };

    let orphan = evaluate("faxy");
    let report = orphan
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "fa.xpt")
        .expect("the split target reported");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a Dataset finding");
    let names = finding
        .scalar_values()
        .iter()
        .find(|value| value.name() == "$list_dataset_names")
        .expect("the dataset-names output");
    let crate::OutputValue::StringList(list) = names.value() else {
        panic!("the dataset-names output is a list");
    };
    assert_eq!(list.values(), ["DM", "FAXY"]);
    let dataset_name = finding
        .scalar_values()
        .iter()
        .find(|value| value.name() == "dataset_name")
        .expect("the dataset-name output");
    assert_eq!(
        dataset_name.value(),
        &crate::OutputValue::Text("FAXY".to_string())
    );

    let linked = evaluate("fadm");
    let report = linked
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "fa.xpt")
        .expect("the split target reported");
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
}

/// The synthetic fixture: `record_count` is the one Dataset
/// Metadata operation that reads target rows. An empty target
/// fails with the implicit `$records_in_dataset` scalar output;
/// a non-empty target passes, and the shared cache invokes the
/// loader exactly once.
#[test]
fn record_count_loads_the_target_once() {
    let yaml = SYNTH_PIPE_RECORD_COUNT;
    let schema = Arc::new(Schema::new(vec![Field::new(
        "AETERM",
        DataType::Utf8,
        true,
    )]));
    let evaluate = |rows: Vec<Option<&str>>| {
        let batches = vec![RecordBatch::try_new(schema.clone(), vec![text_column(rows)]).unwrap()];
        let calls = std::cell::RefCell::new(Vec::new());
        let rule = parse_rule(yaml);
        let entries = [crate::DatasetEntry::new("ae.xpt").with_schema(&schema)];
        let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
        let submission = evaluate_submission(
            &rule,
            &inventory,
            &crate::reference::define_xml::ReferenceData::new(),
            &Budget::default(),
            |id| {
                calls.borrow_mut().push(id.to_string());
                Ok::<_, std::convert::Infallible>(Some(batches.clone()))
            },
        )
        .unwrap();
        (submission, calls)
    };

    let (empty, calls) = evaluate(Vec::new());
    let report = select_metadata_report(&empty);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a Dataset finding");
    let output = finding
        .scalar_values()
        .iter()
        .find(|value| value.name() == "$records_in_dataset")
        .expect("the implicit record-count output");
    assert_eq!(output.value(), &crate::OutputValue::Int64(0));
    assert_eq!(output.source_dataset_id(), Some("ae.xpt"));
    assert_eq!(*calls.borrow(), vec!["ae.xpt".to_string()]);

    let (nonempty, calls) = evaluate(vec![Some("a"), Some("b"), Some("c")]);
    let report = select_metadata_report(&nonempty);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
    assert_eq!(*calls.borrow(), vec!["ae.xpt".to_string()]);
}

/// Operation-input preflights precede the count's target load, and
/// a count naming a source domain is rejected before any load
/// rather than silently evaluated with target batches.
#[test]
fn dataset_metadata_count_preflight_precedes_loading() {
    let yaml = SYNTH_PIPE_RECORD_COUNT;
    let mixed = yaml.replace(
            "Operations:\n",
            "Operations:\n  - id: $dataset_size\n    name: dataset_size\n    operator: extract_metadata\n",
        );
    let rule = parse_rule(&mixed);
    let entries = [crate::DatasetEntry::new("ae.xpt")];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(Some(Vec::new()))
        },
    )
    .unwrap();
    let report = select_metadata_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_attribute");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
    assert!(calls.borrow().is_empty());

    // A count naming the target's own domain is the target table
    // under the orthogonal source resolution: it loads once and
    // evaluates instead of being shape-rejected.
    let sourced = yaml.replace(
        "    operator: record_count",
        "    operator: record_count\n    domain: AE",
    );
    let schema = Arc::new(Schema::new(vec![Field::new(
        "AETERM",
        DataType::Utf8,
        true,
    )]));
    let batches = vec![
        RecordBatch::try_new(
            schema.clone(),
            vec![text_column(vec![Some("a"), Some("b")])],
        )
        .unwrap(),
    ];
    let rule = parse_rule(&sourced);
    let entries = [crate::DatasetEntry::new("ae.xpt")
        .with_domain("AE")
        .with_schema(&schema)];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let calls = std::cell::RefCell::new(Vec::new());
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            calls.borrow_mut().push(id.to_string());
            Ok::<_, std::convert::Infallible>(Some(batches.clone()))
        },
    )
    .unwrap();
    let report = select_metadata_report(&submission);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
    assert_eq!(*calls.borrow(), vec!["ae.xpt".to_string()]);
}

/// A count naming a different domain counts that table's rows
/// through the same source resolution the row-scan path uses.
#[test]
fn dataset_metadata_count_reads_a_named_source_domain() {
    let yaml = &SYNTH_PIPE_RECORD_COUNT
        .replace(
            "    operator: record_count",
            "    operator: record_count\n    domain: DM",
        )
        .replace("value: 0", "value: 3");
    let schema = Arc::new(Schema::new(vec![Field::new(
        "USUBJID",
        DataType::Utf8,
        true,
    )]));
    let batches = vec![
        RecordBatch::try_new(
            schema.clone(),
            vec![text_column(vec![Some("01"), Some("02"), Some("03")])],
        )
        .unwrap(),
    ];
    let rule = parse_rule(&yaml);
    let entries = [
        crate::DatasetEntry::new("ae.xpt").with_domain("AE"),
        crate::DatasetEntry::new("dm.xpt")
            .with_domain("DM")
            .with_schema(&schema),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |id| {
            Ok::<_, std::convert::Infallible>(match id {
                "dm.xpt" => Some(batches.clone()),
                _ => None,
            })
        },
    )
    .unwrap();
    let report = select_metadata_report(&submission);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let finding = report.dataset_finding().expect("a Dataset finding");
    let output = finding
        .scalar_values()
        .iter()
        .find(|value| value.name() == "$records_in_dataset")
        .expect("the implicit record-count output");
    assert_eq!(output.value(), &crate::OutputValue::Int64(3));

    // A missing source table is the ordinary missing-input
    // diagnostic, not a shape rejection.
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |_| Ok::<_, std::convert::Infallible>(None),
    )
    .unwrap();
    let report = select_metadata_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_input");
    assert!(diagnostic.message.contains("dm.xpt"), "{diagnostic:?}");
}

/// A grouped count has no grain to bind in the one-row metadata
/// projection: the missing key column leaves the row
/// indeterminate, so it skips rather than erroring.
#[test]
fn dataset_metadata_grouped_count_is_a_definition_failure() {
    let yaml = &SYNTH_PIPE_RECORD_COUNT.replace(
        "    operator: record_count",
        "    operator: record_count
    group:
      - AEDECOD",
    );
    assert_definition_diagnostic(&yaml, "unsupported_definition", "Operations[0]");
}

/// Metadata operation input failures keep the legacy metadata
/// vocabulary and the declaring operation's path.
#[test]
fn dataset_metadata_operation_inputs_report_missing_attributes() {
    let size_yaml = SYNTH_PIPE_DATASET_SIZE;
    let rule = parse_rule(size_yaml);
    let entries = [crate::DatasetEntry::new("ae.xpt")];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        never_load,
    )
    .unwrap();
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "ae.xpt")
        .expect("the target reported");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_attribute");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));

    let names_yaml = SYNTH_PIPE_DATASET_NAMES;
    let rule = parse_rule(names_yaml);
    let entries = [
        crate::DatasetEntry::new("unnamed.xpt"),
        crate::DatasetEntry::new("fa.xpt")
            .with_name("fadm")
            .with_kind(crate::DatasetKind::Split),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        never_load,
    )
    .unwrap();
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "fa.xpt")
        .expect("the split target reported");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_attribute");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
}

/// A schema-only operation on a Variable Metadata Check does not
/// require record bodies: the projection still comes from the
/// explicit schema and the loader is never called.
#[test]
fn variable_metadata_schema_operation_does_not_load_records() {
    let yaml = "Core:\n  Id: METATEST\n  Version: \"1\"\n  Status: Draft\nDescription: a test rule\nExecutability: Fully Executable\nAuthorities:\n  - Organization: CDISC\nRule Type: Variable Metadata Check\nSensitivity: Dataset\nScope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\nOperations:\n  - id: $vars\n    operator: get_column_order_from_dataset\nOutcome:\n  Message: message\n  Output Variables: [variable_name]\nCheck:\n  all:\n    - name: variable_label\n      operator: longer_than\n      value: 40\n";
    let schema = variable_label_schema(&[Some("x")]);
    let submission = variable_metadata_submission(yaml, &schema);
    let report = select_metadata_report(&submission);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
}

/// The synthetic fixture: the custom-domain `$domain_list` reads
/// actual submitted `DOMAIN` cells, while the check itself scans
/// schema-projected variable rows. The positive case proves the
/// input is neither the target entry domain nor one value per
/// projected variable row.
#[test]
fn binds_raw_domain_values_to_variable_metadata() {
    let yaml = SYNTH_PIPE_DOMAIN_METADATA;
    let schema = library_schema(&[
        ("DOMAIN", DataType::Utf8, None),
        ("XXTEST", DataType::Utf8, None),
        ("YYBAD", DataType::Utf8, None),
    ]);
    let rule = parse_rule(yaml);
    let references = library_references();
    let run = |domains: Vec<Option<&str>>, provide_table: bool| {
        let rows = domains.len();
        let batch = RecordBatch::try_new(
            schema.clone(),
            vec![
                text_column(domains),
                text_column(vec![None; rows]),
                text_column(vec![None; rows]),
            ],
        )
        .expect("the synthetic fixture is valid");
        let entries = [crate::DatasetEntry::new("xx.xpt")
            .with_domain("XX")
            .with_class("FINDINGS")
            .with_schema(schema.as_ref())];
        let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
        let loads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed_loads = loads.clone();
        let submission = evaluate_submission(
            &rule,
            &inventory,
            &references,
            &Budget::default(),
            move |id| {
                assert_eq!(id, "xx.xpt");
                observed_loads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok::<_, std::convert::Infallible>(provide_table.then(|| vec![batch.clone()]))
            },
        )
        .unwrap();
        (submission, loads.load(std::sync::atomic::Ordering::Relaxed))
    };

    fn select_xx_report(submission: &crate::SubmissionReport) -> &RuleReport {
        submission
            .reports()
            .iter()
            .find(|report| report.dataset_id() == "xx.xpt")
            .expect("the XX target reported")
    }
    let (submission, loads) = run(vec![Some("XX"), None, Some("XX")], true);
    let report = select_xx_report(&submission);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    assert_eq!(loads, 1);
    let findings = report.variable_findings();
    assert_eq!(findings.len(), 1);
    let finding = &findings[0];
    assert_eq!(finding.variable_name(), "YYBAD");
    assert_eq!(finding.variable_order_number(), 3);
    assert_eq!(finding.values()[0].name(), "$domain_list");
    let crate::OutputValue::StringList(list) = finding.values()[0].value() else {
        panic!(
            "expected a StringList output: {:?}",
            finding.values()[0].value()
        );
    };
    assert_eq!(list.values(), ["XX"]);
    assert_eq!(finding.values()[1].name(), "variable_name");
    assert_eq!(
        finding.values()[1].value(),
        &crate::OutputValue::Text("YYBAD".to_string())
    );

    let (submission, loads) = run(vec![Some("XX"), Some("YY"), Some("XX")], true);
    let report = select_xx_report(&submission);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
    assert!(report.variable_findings().is_empty());
    assert_eq!(loads, 1);

    let (submission, loads) = run(vec![Some("XX"), None, Some("XX")], false);
    let report = select_xx_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().map(|diagnostic| diagnostic.code),
        Some("missing_input")
    );
    assert!(report.variable_findings().is_empty());
    assert_eq!(loads, 1);
}

fn define_contents_class_define(class: &str) -> Arc<crate::DefineMetadata> {
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1"><MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
    <ItemGroupDef OID="IG.XX" Name="XX" def:IsNonStandard="Yes">
      <def:Class Name="{class}"/>
      <ItemRef ItemOID="IT.XX.XXORRES" OrderNumber="1"/>
    </ItemGroupDef>
    <ItemDef OID="IT.XX.XXORRES" Name="XXORRES"/>
  </MetaDataVersion></Study>
</ODM>"#
    );
    Arc::new(
        crate::DefineMetadata::from_xml(&xml, None, None, &Budget::default())
            .expect("the contents Define fixture parses"),
    )
}

#[test]
fn define_contents_dataset_patterns_read_raw_presence() {
    for (yaml, class, expanded) in [
        (SYNTH_PIPE_DEFINE_CONTENTS, "FINDINGS", "XXTESTCD"),
        (SYNTH_PIPE_DEFINE_PATTERNS, "INTERVENTIONS", "XXTRT"),
    ] {
        let rule = parse_rule(yaml);
        let references = library_references().with_define(define_contents_class_define(class));
        let run = |schema: Arc<Schema>, batch: RecordBatch| {
            let entries = [crate::DatasetEntry::new("xx.xpt")
                .with_name("XX")
                .with_domain("XX")
                .with_schema(schema.as_ref())];
            let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
            evaluate_submission(
                &rule,
                &inventory,
                &references,
                &Budget::default(),
                move |_| Ok::<_, std::convert::Infallible>(Some(vec![batch.clone()])),
            )
            .unwrap()
        };

        let schema = Arc::new(Schema::new(vec![
            Field::new("DOMAIN", DataType::Utf8, true),
            Field::new("XXORRES", DataType::Utf8, true),
        ]));
        let batch = RecordBatch::try_new(
            schema.clone(),
            vec![
                text_column(vec![Some("XX")]),
                text_column(vec![Some("result")]),
            ],
        )
        .unwrap();
        let submission = run(schema, batch);
        let report = submission
            .reports()
            .iter()
            .find(|report| report.dataset_id() == "xx.xpt")
            .expect("the XX target reported");
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "diagnostic: {:?}",
            report.diagnostic()
        );
        assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
        let finding = report.dataset_finding().expect("a Dataset finding");
        assert_eq!(finding.failing_rows().len(), 1);
        assert_eq!(finding.values()[0].name(), "domain");
        assert_eq!(finding.values()[0].value(), "XX");
        assert_eq!(finding.values()[1].name(), expanded);
        assert_eq!(finding.values()[1].value(), "Not in dataset");
        assert_eq!(finding.values()[2].name(), "define_dataset_class");
        assert_eq!(finding.values()[2].value(), class);

        let schema = Arc::new(Schema::new(vec![
            Field::new("DOMAIN", DataType::Utf8, true),
            Field::new("XXORRES", DataType::Utf8, true),
            Field::new(expanded, DataType::Utf8, true),
        ]));
        let batch = RecordBatch::try_new(
            schema.clone(),
            vec![
                text_column(vec![Some("XX")]),
                text_column(vec![Some("result")]),
                text_column(vec![None]),
            ],
        )
        .unwrap();
        let submission = run(schema, batch);
        let report = submission
            .reports()
            .iter()
            .find(|report| report.dataset_id() == "xx.xpt")
            .expect("the XX target reported");
        assert_eq!(
            report.outcome(),
            Some(crate::CheckOutcome::Pass),
            "an all-null physically present {expanded} column counts as present; diagnostic: {:?}",
            report.diagnostic()
        );
    }
}

#[test]
fn define_contents_dataset_missing_library_never_loads() {
    let yaml = SYNTH_PIPE_DEFINE_CONTENTS;
    let rule = parse_rule(yaml);
    let references = crate::reference::define_xml::ReferenceData::new()
        .with_define(define_contents_class_define("FINDINGS"));
    let schema = Arc::new(Schema::new(vec![
        Field::new("DOMAIN", DataType::Utf8, true),
        Field::new("XXORRES", DataType::Utf8, true),
    ]));
    let entries = [crate::DatasetEntry::new("xx.xpt")
        .with_name("XX")
        .with_domain("XX")
        .with_schema(schema.as_ref())];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &references,
        &Budget::default(),
        never_load,
    )
    .unwrap();
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "xx.xpt")
        .expect("the XX target reported");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_library");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
}

#[test]
fn define_contents_record_key_uniqueness_reports_original_rows() {
    let yaml = SYNTH_PIPE_RECORD_KEY;
    let rule = parse_rule(yaml);
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1"><MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
    <ItemGroupDef OID="IG.AE" Name="AE">
      <ItemRef ItemOID="IT.AE.AESEQ" OrderNumber="1" KeySequence="1" Role="Identifier"/>
    </ItemGroupDef>
    <ItemDef OID="IT.AE.AESEQ" Name="AESEQ"/>
  </MetaDataVersion></Study>
</ODM>"#;
    let define = crate::DefineMetadata::from_xml(xml, None, None, &Budget::default())
        .expect("the key Define fixture parses");
    let references =
        crate::reference::define_xml::ReferenceData::new().with_define(Arc::new(define));
    let schema = Arc::new(Schema::new(vec![Field::new("AESEQ", DataType::Utf8, true)]));
    let batch = RecordBatch::try_new(
        schema.clone(),
        vec![text_column(vec![Some("1"), Some("1"), Some("2")])],
    )
    .unwrap();
    let entries = [crate::DatasetEntry::new("ae.xpt")
        .with_name("AE")
        .with_domain("AE")
        .with_schema(schema.as_ref())];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &references,
        &Budget::default(),
        move |_| Ok::<_, std::convert::Infallible>(Some(vec![batch.clone()])),
    )
    .unwrap();
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "ae.xpt")
        .expect("the AE target reported");
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let findings = report.record_findings();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0].origin().global_row, 0);
    assert_eq!(findings[1].origin().global_row, 1);
    assert_eq!(
        findings[0].values()[0].value(),
        &crate::OutputValue::Text("AESEQ".to_string())
    );
    assert_eq!(
        findings[0].values()[1].value(),
        &crate::OutputValue::Boolean(false)
    );
}

// ---------------------------------------------------------------
// `Value Check with Variable Metadata` — the submitted-cell scan.
// The reduced fixtures preserve the technical rule
// structure and the cell semantics: `Char` schema fields scan their
// text cells, numeric fields are never selected, and findings
// keep the original row coordinates in row-major order.

fn cell_schema() -> Arc<Schema> {
    Arc::new(Schema::new(vec![
        Field::new("CMTRT", DataType::Utf8, true),
        Field::new("CMSTDTC", DataType::Utf8, true),
        Field::new("CMSEQN", DataType::Int64, true),
    ]))
}

fn cell_batch(schema: &Arc<Schema>, cmtrt: Vec<Option<&str>>) -> RecordBatch {
    let rows = cmtrt.len();
    RecordBatch::try_new(
        schema.clone(),
        vec![
            text_column(cmtrt),
            text_column(vec![Some("2020-01-01"); rows]),
            Arc::new(Int64Array::from(
                (1..=rows as i64).map(Some).collect::<Vec<_>>(),
            )) as ArrayRef,
        ],
    )
    .expect("the cell table fixture is valid")
}

fn cell_submission_with_references(
    yaml: &str,
    schema: &Arc<Schema>,
    batch: Option<RecordBatch>,
    references: &crate::reference::define_xml::ReferenceData,
) -> (crate::SubmissionReport, usize) {
    let entries = [crate::DatasetEntry::new("cm.xpt")
        .with_name("CM")
        .with_domain("CM")
        .with_class("EVENTS")
        .with_schema(schema)];
    cell_submission_entries_with_references(yaml, batch, references, &entries)
}

fn cell_submission_entries_with_references(
    yaml: &str,
    batch: Option<RecordBatch>,
    references: &crate::reference::define_xml::ReferenceData,
    entries: &[crate::DatasetEntry<'_>],
) -> (crate::SubmissionReport, usize) {
    let inventory = crate::core::dataset::Inventory::from_entries(entries).unwrap();
    let rule = parse_rule(yaml);
    let loads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed_loads = loads.clone();
    let submission = evaluate_submission(
        &rule,
        &inventory,
        references,
        &Budget::default(),
        move |_| -> Result<Option<Vec<RecordBatch>>, std::convert::Infallible> {
            observed_loads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(batch.clone().map(|batch| vec![batch]))
        },
    )
    .unwrap();
    (submission, loads.load(std::sync::atomic::Ordering::Relaxed))
}

fn cell_report(submission: &crate::SubmissionReport) -> &RuleReport {
    submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "cm.xpt")
        .expect("the CM target reported")
}

/// The failing cells' `(batch_ordinal, global_row, variable_name)`.
fn cell_rows(findings: &[crate::RecordFinding]) -> Vec<(usize, usize, String)> {
    findings
        .iter()
        .map(|finding| {
            (
                finding.origin().batch_ordinal,
                finding.origin().global_row,
                finding.variable_name().unwrap().to_string(),
            )
        })
        .collect()
}

/// A schema of nullable Utf8 fields with the given names plus a
/// trailing Int64 `<prefix>SEQN` sequence field.
fn cell_text_schema(names: &[&str], seq: &str) -> Arc<Schema> {
    let mut fields: Vec<Field> = names
        .iter()
        .map(|name| Field::new(*name, DataType::Utf8, true))
        .collect();
    fields.push(Field::new(seq, DataType::Int64, true));
    Arc::new(Schema::new(fields))
}

/// A batch over [`cell_text_schema`]: one text column per field
/// plus a 1-based integer sequence column.
fn cell_text_batch(schema: &Arc<Schema>, columns: Vec<Vec<Option<&str>>>) -> RecordBatch {
    let rows = columns[0].len();
    let mut arrays: Vec<ArrayRef> = columns.into_iter().map(text_column).collect();
    arrays.push(Arc::new(Int64Array::from(
        (1..=rows as i64).map(Some).collect::<Vec<_>>(),
    )) as ArrayRef);
    RecordBatch::try_new(schema.clone(), arrays).expect("the text cell fixture is valid")
}

/// A small real-shaped SDTMIG for the submitted-cell required
/// variables read: CM carries two Required variables and one
/// Expected variable. The IG knows the domain, so no model is
/// needed.
const CELL_REQUIRED_LIBRARY_IG_JSON: &str = r#"{
        "version": "3.4",
        "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
        "classes": [
            {
                "name": "Interventions",
                "ordinal": "1",
                "datasets": [
                    {
                        "name": "CM",
                        "ordinal": "1",
                        "datasetVariables": [
                            {"name": "STUDYID", "ordinal": "1", "core": "Req"},
                            {"name": "CMTRT", "ordinal": "2", "core": "Req"},
                            {"name": "CMORRES", "ordinal": "3", "core": "Exp"}
                        ]
                    }
                ]
            }
        ]
    }"#;

fn cell_required_library_references() -> crate::reference::define_xml::ReferenceData {
    let library = Arc::new(
        crate::LibraryMetadata::from_json(
            "sdtmig",
            "3.4",
            CELL_REQUIRED_LIBRARY_IG_JSON,
            None,
            &Budget::default(),
        )
        .expect("the required-variables library fixture parses"),
    );
    crate::reference::define_xml::ReferenceData::new().with_library(library)
}

/// A `required_variables` operation inside a nested `any` unions
/// with the other selectors just like a literal membership —
/// here the union selects both Required fields and the literal
/// non-Required field.
#[test]
fn cell_dataset_operation_selector_in_nested_any() {
    let yaml = cell_dataset_yaml(
            &cell_outputs(&["variable_name", "variable_value"]),
            "  all:\n    - any:\n        - name: variable_name\n          operator: is_contained_by\n          value: $required_variables\n        - name: variable_name\n          operator: equal_to\n          value: CMORRES\n          value_is_literal: true\n    - name: variable_value\n      operator: empty\n",
        )
        .replace(
            "Outcome:",
            "Operations:\n  - id: $required_variables\n    operator: required_variables\nOutcome:",
        );
    let schema = cell_text_schema(&["STUDYID", "CMTRT", "CMORRES"], "CMSEQN");
    let batch = cell_text_batch(&schema, vec![vec![Some("")], vec![None], vec![Some("")]]);
    let references = cell_required_library_references();
    let (submission, loads) =
        cell_submission_with_references(&yaml, &schema, Some(batch), &references);
    let report = cell_report(&submission);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(loads, 1);
    assert_eq!(
        cell_rows(report.record_findings()),
        [
            (0, 0, "STUDYID".to_string()),
            (0, 0, "CMTRT".to_string()),
            (0, 0, "CMORRES".to_string()),
        ]
    );
}

/// The Library read is an operation input resolved before the
/// table loader: a missing Library or missing target domain
/// reports at the operation path and never loads the target.
#[test]
fn cell_dataset_required_operation_input_failures() {
    let yaml = SYNTH_PIPE_REQUIRED_EMPTY;
    let schema = cell_text_schema(&["STUDYID", "CMTRT"], "CMSEQN");
    let batch = cell_text_batch(&schema, vec![vec![Some("S1")], vec![Some("drug")]]);

    let (submission, loads) = cell_submission_with_references(
        yaml,
        &schema,
        Some(batch.clone()),
        &crate::reference::define_xml::ReferenceData::new(),
    );
    let report = cell_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_library");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
    assert_eq!(loads, 0);

    let references = cell_required_library_references();
    let entries = [crate::DatasetEntry::new("cm.xpt")
        .with_name("CM")
        .with_class("EVENTS")
        .with_schema(&schema)];
    let (submission, loads) =
        cell_submission_entries_with_references(yaml, Some(batch), &references, &entries);
    let report = cell_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a diagnostic");
    assert_eq!(diagnostic.code, "missing_attribute");
    assert_eq!(diagnostic.path.as_deref(), Some("Operations[0]"));
    assert_eq!(loads, 0);
}

/// The `Dataset` form's adoption boundaries: the `Record`-only
/// selector and value leaf shapes, a second selector, a `row_number`
/// output, and the prefix leaf at `Record` sensitivity are all
/// unsupported — while a selector matching nothing skips and a
/// missing table is incomplete.
#[test]
fn cell_dataset_dataset_sensitivity_boundaries() {
    let dataset_yaml = |outputs: &str, check: &str| {
        cell_dataset_yaml(outputs, check).replace("Sensitivity: Record", "Sensitivity: Dataset")
    };
    let literal = "    - name: variable_name\n      operator: equal_to\n      value: DOMAIN\n      value_is_literal: true\n";
    let prefix = "    - name: dataset_name\n      operator: prefix_not_equal_to\n      prefix: 2\n      value: variable_value\n";
    let schema = cell_text_schema(&["STUDYID", "DOMAIN", "USUBJID"], "LBSEQN");
    let batch = cell_text_batch(
        &schema,
        vec![vec![Some("S")], vec![Some("XX")], vec![Some("U")]],
    );
    let entries = [crate::DatasetEntry::new("cm.xpt")
        .with_name("CM")
        .with_domain("CM")
        .with_class("EVENTS")
        .with_schema(&schema)];

    // Selector composition is no longer limited to one literal
    // equality, and value leaves are not limited to the published
    // prefix shape.
    for check in [
        "  all:\n    - name: variable_name\n      operator: ends_with\n      value: MAIN\n      value_is_literal: true\n    - name: dataset_name\n      operator: prefix_not_equal_to\n      prefix: 2\n      value: variable_value\n".to_string(),
        format!("  all:\n{literal}    - name: variable_value\n      operator: empty\n"),
        format!("  all:\n{literal}{literal}{prefix}"),
    ] {
        let yaml = dataset_yaml(&cell_outputs(&["variable_name"]), &check);
        parse_rule(&yaml);
    }

    // A `row_number` output — a per-row index has no place in a
    // whole-field finding.
    let yaml = dataset_yaml(
        &cell_outputs(&["variable_name", "row_number"]),
        &format!("  all:\n{literal}{prefix}"),
    );

    assert_definition_diagnostic(&yaml, "unsupported_definition", "Outcome.Output Variables");

    // The mixed schema/row-value prefix leaf is an ordinary value
    // predicate at `Record` sensitivity too.
    let yaml = cell_dataset_yaml(
        &cell_outputs(&["variable_name"]),
        &format!("  all:\n{literal}{prefix}"),
    );
    parse_rule(&yaml);

    // A selector matching no submitted column skips — the findings
    // shape is the Dataset form's empty variant.
    let yaml = dataset_yaml(
        &cell_outputs(&["variable_name"]),
        &format!(
            "  all:\n    - name: variable_name\n      operator: equal_to\n      value: ZZZZ\n      value_is_literal: true\n{prefix}"
        ),
    );
    let (submission, _) = cell_submission_entries_with_references(
        &yaml,
        Some(batch.clone()),
        &crate::reference::define_xml::ReferenceData::new(),
        &entries,
    );
    let report = cell_report(&submission);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "no_matching_columns");
    assert!(report.dataset_finding().is_none());
    assert!(report.record_findings().is_empty());

    // A missing table is incomplete.
    let yaml = dataset_yaml(
        &cell_outputs(&["variable_name"]),
        &format!("  all:\n{literal}{prefix}"),
    );
    let (submission, _) = cell_submission_entries_with_references(
        &yaml,
        None,
        &crate::reference::define_xml::ReferenceData::new(),
        &entries,
    );
    let report = cell_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "missing_input");

    // The prefix leaf always consumes `dataset_name` — a dataset
    // declaring no name reports before the table load.
    let nameless = [crate::DatasetEntry::new("cm.xpt")
        .with_domain("CM")
        .with_class("EVENTS")
        .with_schema(&schema)];
    let yaml = dataset_yaml(
        &cell_outputs(&["variable_name"]),
        &format!("  all:\n{literal}{prefix}"),
    );
    let (submission, loads) = cell_submission_entries_with_references(
        &yaml,
        Some(batch.clone()),
        &crate::reference::define_xml::ReferenceData::new(),
        &nameless,
    );
    let report = cell_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "missing_attribute");
    assert_eq!(loads, 0);

    // A zero-row table whose schema carries the selected field
    // scans nothing — the empty-input skip.
    let empty = cell_text_batch(&schema, vec![vec![], vec![], vec![]]);
    let yaml = dataset_yaml(
        &cell_outputs(&["variable_name"]),
        &format!("  all:\n{literal}{prefix}"),
    );
    let (submission, _) = cell_submission_entries_with_references(
        &yaml,
        Some(empty),
        &crate::reference::define_xml::ReferenceData::new(),
        &entries,
    );
    let report = cell_report(&submission);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "empty_input");

    // A selected field whose Arrow type the prefix leaf cannot
    // consume reports the engine's type diagnostic.
    let numeric = Arc::new(Schema::new(vec![
        Field::new("STUDYID", DataType::Utf8, true),
        Field::new("DOMAIN", DataType::Int64, true),
    ]));
    let numeric_entries = [crate::DatasetEntry::new("cm.xpt")
        .with_name("CM")
        .with_domain("CM")
        .with_class("EVENTS")
        .with_schema(&numeric)];
    let numeric_batch = RecordBatch::try_new(
        numeric.clone(),
        vec![
            text_column(vec![Some("S")]),
            Arc::new(Int64Array::from(vec![Some(1)])) as ArrayRef,
        ],
    )
    .expect("the numeric batch builds");
    let yaml = dataset_yaml(
        &cell_outputs(&["variable_name"]),
        &format!("  all:\n{literal}{prefix}"),
    );
    let (submission, _) = cell_submission_entries_with_references(
        &yaml,
        Some(numeric_batch),
        &crate::reference::define_xml::ReferenceData::new(),
        &numeric_entries,
    );
    let report = cell_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "evaluation_error");
}

/// A small 2.1 define for the cell Define check: `AE` carries
/// `AEDUR` (Derived — `is_collected` false), `AESEQ` (Collected),
/// and `AENUL` (no `Origin` — null attributes). Mirrors the legacy
/// integration fixture.
const CELL_DEFINE_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
  <Study OID="S1">
    <MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
      <ItemGroupDef OID="IG.AE" Name="AE">
        <ItemRef ItemOID="IT.AE.AEDUR"/>
        <ItemRef ItemOID="IT.AE.AESEQ"/>
        <ItemRef ItemOID="IT.AE.AENUL"/>
      </ItemGroupDef>
      <ItemDef OID="IT.AE.AEDUR" Name="AEDUR">
        <def:Origin Type="Derived"/>
      </ItemDef>
      <ItemDef OID="IT.AE.AESEQ" Name="AESEQ">
        <def:Origin Type="Collected"/>
      </ItemDef>
      <ItemDef OID="IT.AE.AENUL" Name="AENUL"/>
    </MetaDataVersion>
  </Study>
</ODM>
"#;

/// The AE cell-Define target: file `ae.xpt`, name and domain `AE`.
fn cell_define_entries(schema: &Arc<Schema>) -> [crate::DatasetEntry<'_>; 1] {
    [crate::DatasetEntry::new("ae.xpt")
        .with_name("AE")
        .with_domain("AE")
        .with_class("EVENTS")
        .with_kind(crate::DatasetKind::Regular)
        .with_schema(schema)]
}

/// Extracts the `ae.xpt` report from a synthetic submission.
fn ae_report(submission: &crate::SubmissionReport) -> &crate::rule::RuleReport {
    submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "ae.xpt")
        .expect("the AE target reported")
}

/// The operation's Define variable resolution precedes the table
/// load: a missing Define reference or variable reports without
/// invoking the loader.
#[test]
fn collected_variable_reference_failures_precede_the_load() {
    let yaml = SYNTH_PIPE_COLLECTED_DUR;
    let schema = cell_text_schema(&["AEDUR"], "AESEQN");
    let entries = cell_define_entries(&schema);
    // No Define reference at all.
    let empty = crate::reference::define_xml::ReferenceData::new();
    let (submission, loads) = cell_submission_entries_with_references(yaml, None, &empty, &entries);
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "ae.xpt")
        .expect("the AE target reported");
    assert_eq!(
        report.status(),
        ExecutionStatus::Incomplete,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(loads, 0, "the loader must not run");

    // The Define resolves but carries no `--DUR` variable.
    let xml = CELL_DEFINE_XML
            .replace("        <ItemRef ItemOID=\"IT.AE.AEDUR\"/>\n", "")
            .replace(
                "      <ItemDef OID=\"IT.AE.AEDUR\" Name=\"AEDUR\">\n        <def:Origin Type=\"Derived\"/>\n      </ItemDef>\n",
                "",
            );
    let define = Arc::new(
        crate::reference::define_xml::DefineMetadata::from_xml(
            &xml,
            None,
            None,
            &Budget::default(),
        )
        .expect("the define fixture parses"),
    );
    let references = crate::reference::define_xml::ReferenceData::new().with_define(define);
    let schema = cell_text_schema(&["AEDUR"], "AESEQN");
    let batch = cell_text_batch(&schema, vec![vec![Some("PT8H")]]);
    let entries = cell_define_entries(&schema);
    let (submission, loads) =
        cell_submission_entries_with_references(yaml, Some(batch), &references, &entries);
    let report = submission
        .reports()
        .iter()
        .find(|report| report.dataset_id() == "ae.xpt")
        .expect("the AE target reported");
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(loads, 0, "the loader must not run");
}

/// A small SDTMIG 3.4 library for the cell Library check — the
/// AE domain: `AEYN` links `C66742`, `AEOPT` links `C66739`,
/// `AEEXT` the extensible `C88888`, `AEMULTI` two codes, and
/// `AETERM` carries no codelist link. Mirrors the legacy
/// integration fixture.
const CELL_LIBRARY_IG_JSON: &str = r#"{
        "version": "3.4",
        "_links": {
            "self": {"href": "/mdr/sdtmig/3-4"},
            "model": {"href": "/mdr/sdtm/2-0"}
        },
        "classes": [
            {
                "name": "Events",
                "ordinal": "1",
                "datasets": [
                    {
                        "name": "AE",
                        "ordinal": "1",
                        "datasetVariables": [
                            {"name": "AETERM", "ordinal": "1", "simpleDatatype": "Char"},
                            {
                                "name": "AEYN",
                                "ordinal": "2",
                                "simpleDatatype": "Char",
                                "_links": {"codelist": [{"href": "/mdr/ct/sdtmct-2024-09-27/C66742"}]}
                            },
                            {
                                "name": "AEOPT",
                                "ordinal": "3",
                                "simpleDatatype": "Char",
                                "_links": {"codelist": [{"href": "/mdr/ct/sdtmct-2024-09-27/C66739"}]}
                            },
                            {
                                "name": "AEEXT",
                                "ordinal": "4",
                                "simpleDatatype": "Char",
                                "_links": {"codelist": [{"href": "/mdr/ct/sdtmct-2024-09-27/C88888"}]}
                            },
                            {
                                "name": "AEMULTI",
                                "ordinal": "5",
                                "simpleDatatype": "Char",
                                "_links": {"codelist": [
                                    {"href": "/mdr/ct/sdtmct-2024-09-27/C66742"},
                                    {"href": "/mdr/ct/sdtmct-2024-09-27/C66739"}
                                ]}
                            }
                        ]
                    }
                ]
            }
        ]
    }"#;

/// SDTM CT 2024-09-27: the non-extensible `C66742`/`NY` carries
/// terms `Y`, `N`; the non-extensible `C66739`/`OPTS` carries
/// `OPT1`, `OPT2`; `C88888` is extensible.
const CELL_LIBRARY_CT_JSON: &str = r#"{
        "version": "2024-09-27",
        "codelists": [
            {
                "conceptId": "C66742",
                "submissionValue": "NY",
                "extensible": "false",
                "terms": [
                    {"conceptId": "C1", "submissionValue": "Y"},
                    {"conceptId": "C2", "submissionValue": "N"}
                ]
            },
            {
                "conceptId": "C66739",
                "submissionValue": "OPTS",
                "extensible": "false",
                "terms": [
                    {"conceptId": "C4", "submissionValue": "OPT1"},
                    {"conceptId": "C5", "submissionValue": "OPT2"}
                ]
            },
            {
                "conceptId": "C88888",
                "submissionValue": "EXTLIST",
                "extensible": "true",
                "terms": [
                    {"conceptId": "C6", "submissionValue": "X1"}
                ]
            }
        ]
    }"#;

/// The Library/CT references for the cell Library check.
fn cell_library_references() -> crate::reference::define_xml::ReferenceData {
    let library = Arc::new(
        crate::LibraryMetadata::from_json(
            "sdtmig",
            "3.4",
            CELL_LIBRARY_IG_JSON,
            None,
            &Budget::default(),
        )
        .expect("the library fixture parses"),
    );
    let package = Arc::new(
        crate::CtMetadata::from_json(
            "sdtmct-2024-09-27",
            CELL_LIBRARY_CT_JSON,
            &Budget::default(),
        )
        .expect("the CT fixture parses"),
    );
    crate::reference::define_xml::ReferenceData::new()
        .with_library(library)
        .with_ct_package(package)
        .expect("the package registers")
}

/// The AE cell-Library target: file `ae.xpt`, name and domain `AE`.
fn cell_library_entries(schema: &Arc<Schema>) -> [crate::DatasetEntry<'_>; 1] {
    [crate::DatasetEntry::new("ae.xpt")
        .with_name("AE")
        .with_domain("AE")
        .with_class("EVENTS")
        .with_kind(crate::DatasetKind::Regular)
        .with_schema(schema)]
}

/// Runs the synthetic yaml against a one-batch AE table built
/// from `columns` over the named text fields, returning the
/// submission report and the loader invocation count.
fn run_ct_membership_fixture(
    yaml: &str,
    batch: Option<RecordBatch>,
    references: &crate::reference::define_xml::ReferenceData,
    schema: &Arc<Schema>,
) -> (crate::SubmissionReport, usize) {
    let entries = cell_library_entries(schema);
    cell_submission_entries_with_references(yaml, batch, references, &entries)
}

/// The reference failures precede any table read: a missing
/// Library reports `missing_library` without invoking the loader,
/// and a missing conditioned CT package reports with the
/// operation path — both before `missing_input` could surface.
#[test]
fn ct_reference_failures_precede_the_load() {
    let yaml = SYNTH_PIPE_CT_MEMBERSHIP;
    let schema = cell_text_schema(&["AEYN"], "AESEQN");
    let batch = cell_text_batch(&schema, vec![vec![Some("U")]]);

    // No Library at all.
    let (submission, loads) = run_ct_membership_fixture(
        yaml,
        Some(batch.clone()),
        &crate::reference::define_xml::ReferenceData::new(),
        &schema,
    );
    let report = ae_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().expect("diagnostic").code,
        "missing_library"
    );
    assert_eq!(loads, 0);

    // A Library without the CT packages the conditions select.
    let library_only = crate::reference::define_xml::ReferenceData::new().with_library(Arc::new(
        crate::LibraryMetadata::from_json(
            "sdtmig",
            "3.4",
            CELL_LIBRARY_IG_JSON,
            None,
            &Budget::default(),
        )
        .expect("the library fixture parses"),
    ));
    let (submission, loads) = run_ct_membership_fixture(yaml, Some(batch), &library_only, &schema);
    let report = ae_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("diagnostic");
    assert_eq!(diagnostic.code, "missing_reference");
    assert!(
        diagnostic
            .path
            .as_deref()
            .is_some_and(|path| path.starts_with("Operations")),
        "the failure carries the operation path: {:?}",
        diagnostic.path
    );
    assert_eq!(loads, 0);
}

/// A dataset without a domain attribute cannot resolve its
/// Library variables — the missing-attribute incomplete precedes
/// the table read.
#[test]
fn ct_missing_domain_precedes_the_load() {
    let yaml = SYNTH_PIPE_CT_MEMBERSHIP;
    let schema = cell_text_schema(&["AEYN"], "AESEQN");
    let entries = [crate::DatasetEntry::new("ae.xpt")
        .with_name("AE")
        .with_class("EVENTS")
        .with_kind(crate::DatasetKind::Regular)
        .with_schema(&schema)];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let rule = parse_rule(yaml);
    let loads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed_loads = loads.clone();
    let batch = cell_text_batch(&schema, vec![vec![Some("U")]]);
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &cell_library_references(),
        &Budget::default(),
        move |_| -> Result<Option<Vec<RecordBatch>>, std::convert::Infallible> {
            observed_loads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(Some(vec![batch.clone()]))
        },
    )
    .unwrap();
    let report = ae_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(
        report.diagnostic().expect("diagnostic").code,
        "missing_attribute"
    );
    assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 0);
}

/// A nullable `Utf8` field declaring `length` metadata.
fn length_field(name: &str, length: &str) -> Field {
    Field::new(name, DataType::Utf8, true)
        .with_metadata(HashMap::from([("length".to_string(), length.to_string())]))
}

/// A `Value Check with Variable Metadata` YAML at the given
/// sensitivity carrying the given grouping, operations, outputs,
/// and check body.
fn cell_variable_group_yaml(
    ops: &str,
    grouping: &str,
    sensitivity: &str,
    outputs: &str,
    check: &str,
) -> String {
    format!(
        "Core:\n  Id: SUBVAL\n  Version: \"1\"\n  Status: Draft\n\
             Description: a test rule\n\
             Executability: Fully Executable\n\
             Authorities:\n  - Organization: CDISC\n\
             Rule Type: Value Check with Variable Metadata\n\
             Sensitivity: {sensitivity}\n\
             {grouping}\
             Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
             {ops}\
             Outcome:\n  Message: a message\n  Output Variables:\n{outputs}\
             Check:\n{check}"
    )
}

/// The synthetic operation block.
const GROUP_MAX_OPS: &str = "Operations:\n  - id: $max_variable_value_length\n    name: variable_value_length\n    operator: max\n    group:\n      - variable_name\n    use_rule_type_table: true\n";

/// The synthetic outputs.
const GROUP_OUTPUTS: &str =
    "    - variable_name\n    - $max_variable_value_length\n    - variable_length\n";

/// The synthetic check body.
const GROUP_CHECK: &str = "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - any:\n        - all:\n            - name: $max_variable_value_length\n              operator: greater_than\n              value: 0\n            - name: variable_length\n              operator: greater_than\n              value: $max_variable_value_length\n        - all:\n            - any:\n                - name: $max_variable_value_length\n                  operator: equal_to\n                  value: 0\n                - name: $max_variable_value_length\n                  operator: empty\n            - name: variable_length\n              operator: greater_than\n              value: 1\n";

/// The verbatim Group shape's adoption boundaries: grouping keys,
/// the operations contract, the output vocabulary, and the value
/// leaf vocabulary.
#[test]
fn grouped_duration_form_boundaries() {
    let schema = Arc::new(Schema::new(vec![length_field("QVAL", "9")]));
    let batch = RecordBatch::try_new(schema.clone(), vec![text_column(vec![Some("x")])]).unwrap();
    let run = |yaml: &str| {
        let entries = [crate::DatasetEntry::new("cm.xpt")
            .with_name("CM")
            .with_domain("CM")
            .with_class("EVENTS")
            .with_schema(&schema)];
        let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
        let rule = parse_rule(yaml);
        let batches = Some(vec![batch.clone()]);
        let submission = evaluate_submission(
            &rule,
            &inventory,
            &crate::reference::define_xml::ReferenceData::new(),
            &Budget::default(),
            move |_| -> Result<Option<Vec<RecordBatch>>, std::convert::Infallible> {
                Ok(batches.clone())
            },
        )
        .unwrap();
        let report = cell_report(&submission);
        (
            report.status(),
            report.diagnostic().and_then(|d| d.path.clone()),
        )
    };
    let grouping = "Grouping_Variables:\n  - variable_name\n";
    let valid =
        || cell_variable_group_yaml(GROUP_MAX_OPS, grouping, "Group", GROUP_OUTPUTS, GROUP_CHECK);

    // The verbatim shape itself is adopted end to end — the
    // reduced single-field fixture fails into one group.
    let (status, _) = run(&valid());
    assert_eq!(status, ExecutionStatus::Succeeded);

    // A second grouping key is not the adopted shape.
    assert_definition_diagnostic(
        &cell_variable_group_yaml(
            GROUP_MAX_OPS,
            "Grouping_Variables:\n  - variable_name\n  - dataset_name\n",
            "Group",
            GROUP_OUTPUTS,
            GROUP_CHECK,
        ),
        "invalid_definition",
        "Grouping_Variables[1]",
    );
    // A row-positional operation requires an input alignment this
    // cell rowspace does not connect, while its check reads only the
    // length columns, so no dangling `$id` rejects first.
    assert_definition_diagnostic(
        &cell_variable_group_yaml(
            "Operations:\n  - id: $other\n    operator: map\n    map:\n      - QVAL: x\n        output: y\n",
            grouping,
            "Group",
            "    - variable_name\n    - variable_length\n",
            "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - name: variable_length\n      operator: greater_than\n      value: 1\n",
        ),
        "unsupported_definition",
        "Operations[0]",
    );
    // The keyed maximum is a fixed metadata-rowspace result, so the
    // Record form may consume it too.
    parse_rule(&cell_variable_group_yaml(
        GROUP_MAX_OPS,
        "",
        "Record",
        GROUP_OUTPUTS,
        GROUP_CHECK,
    ));
    // A `Dataset` sensitivity is not the adopted shape either.
    assert_definition_diagnostic(
        &cell_variable_group_yaml(
            GROUP_MAX_OPS,
            grouping,
            "Dataset",
            GROUP_OUTPUTS,
            GROUP_CHECK,
        ),
        "unsupported_definition",
        "Sensitivity",
    );

    // A non-vocabulary output.
    assert_definition_diagnostic(
        &cell_variable_group_yaml(
            GROUP_MAX_OPS,
            grouping,
            "Group",
            "    - variable_name\n    - dataset_name\n",
            GROUP_CHECK,
        ),
        "invalid_definition",
        "Outcome.Output Variables[1]",
    );
    // A raw-value leaf is not the Group form's vocabulary.
    assert_definition_diagnostic(
            &cell_variable_group_yaml(
                GROUP_MAX_OPS,
                grouping,
                "Group",
                GROUP_OUTPUTS,
                &format!(
                    "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - name: variable_value\n      operator: non_empty\n{}",
                    &GROUP_CHECK["  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n".len()..],
                ),
            ),
            "unsupported_definition",
            "Check",
        );
    // A `not` subtree is not the Group form's vocabulary either.
    assert_definition_diagnostic(
        &cell_variable_group_yaml(
            GROUP_MAX_OPS,
            grouping,
            "Group",
            GROUP_OUTPUTS,
            "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - not:\n        name: variable_length\n        operator: empty\n",
        ),
        "unsupported_definition",
        "Check",
    );
    // Cardinality is not a capability boundary: a second projected
    // max under a distinct id is an independent keyed result, even
    // when consumed only as an output.
    let duplicated = cell_variable_group_yaml(
        &format!(
            "{GROUP_MAX_OPS}  - id: $another\n    name: variable_value_length\n    operator: max\n    group:\n      - variable_name\n    use_rule_type_table: true\n"
        ),
        grouping,
        "Group",
        "    - variable_name\n    - $max_variable_value_length\n    - $another\n    - variable_length\n",
        GROUP_CHECK,
    );
    assert_eq!(run(&duplicated).0, ExecutionStatus::Succeeded);
    // A composition need not declare the projected max when its
    // check and outputs read only fixed metadata columns.
    let without_operations = cell_variable_group_yaml(
        "",
        grouping,
        "Group",
        "    - variable_name\n    - variable_length\n",
        "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - name: variable_length\n      operator: greater_than\n      value: 1\n",
    );
    assert_eq!(run(&without_operations).0, ExecutionStatus::Succeeded);

    // A selector matching no submitted column `Skip`s with the
    // Group finding shape — not the record one.
    let numeric = Arc::new(Schema::new(vec![Field::new("QNUM", DataType::Int64, true)]));
    let entries = [crate::DatasetEntry::new("cm.xpt")
        .with_name("CM")
        .with_domain("CM")
        .with_class("EVENTS")
        .with_schema(&numeric)];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let rule = parse_rule(&valid());
    let numeric_batch = vec![
        RecordBatch::try_new(
            numeric.clone(),
            vec![Arc::new(Int64Array::from(vec![Some(1i64)])) as ArrayRef],
        )
        .unwrap(),
    ];
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        move |_| -> Result<Option<Vec<RecordBatch>>, std::convert::Infallible> {
            Ok(Some(numeric_batch.clone()))
        },
    )
    .unwrap();
    let report = cell_report(&submission);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Skip));
    assert!(
        matches!(report.findings, crate::rule::Findings::Group(_)),
        "the no-match skip carries the Group finding shape"
    );
}

/// A minimal `Value Check with Variable Metadata` YAML at Record
/// sensitivity carrying the given check body and outputs.
fn cell_variable_yaml(outputs: &str, check: &str) -> String {
    format!(
        "Core:\n  Id: CELLTEST\n  Version: \"1\"\n  Status: Draft\n\
             Description: a test rule\n\
             Executability: Fully Executable\n\
             Authorities:\n  - Organization: CDISC\n\
             Rule Type: Value Check with Variable Metadata\n\
             Sensitivity: Record\n\
             Scope:\n  Classes:\n    Include: [ALL]\n  Domains:\n    Include: [ALL]\n\
             Outcome:\n  Message: a message\n  Output Variables:\n{outputs}\
             Check:\n{check}"
    )
}

fn cell_outputs(names: &[&str]) -> String {
    names.iter().map(|name| format!("    - {name}\n")).collect()
}

fn cell_submission_batches(
    yaml: &str,
    schema: &Arc<Schema>,
    batches: Option<Vec<RecordBatch>>,
) -> crate::SubmissionReport {
    let entries = [crate::DatasetEntry::new("cm.xpt")
        .with_name("CM")
        .with_domain("CM")
        .with_class("EVENTS")
        .with_schema(schema)];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let rule = parse_rule(yaml);
    evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        move |_| -> Result<Option<Vec<RecordBatch>>, std::convert::Infallible> {
            Ok(batches.clone())
        },
    )
    .unwrap()
}

/// A minimal `Value Check with Dataset Metadata` YAML at Record
/// sensitivity carrying the given check body and outputs.
fn cell_dataset_yaml(outputs: &str, check: &str) -> String {
    cell_variable_yaml(outputs, check).replace(
        "Rule Type: Value Check with Variable Metadata",
        "Rule Type: Value Check with Dataset Metadata",
    )
}

/// The literal-list membership selector selects a field no suffix
/// selector would catch, and the literal `equal_to` selector
/// intersects with it — here the intersection selects exactly the
/// shared field.
#[test]
fn cell_dataset_list_and_literal_selectors_intersect() {
    let yaml = cell_dataset_yaml(
        &cell_outputs(&["variable_name", "variable_value"]),
        "  all:\n    - name: variable_name\n      operator: is_contained_by\n      value: [TEDUR, TDSTOFF]\n      value_is_literal: true\n    - any:\n        - name: variable_name\n          operator: equal_to\n          value: TDSTOFF\n          value_is_literal: true\n        - name: variable_name\n          operator: ends_with\n          value: DURX\n          value_is_literal: true\n    - name: variable_value\n      operator: non_empty\n",
    );
    let schema = cell_text_schema(&["TEDUR", "TDSTOFF", "FTDUR"], "FTSEQN");
    let batch = cell_text_batch(
        &schema,
        vec![
            vec![Some("x"), Some("y")],
            vec![Some(""), Some("z")],
            vec![Some("w"), Some("v")],
        ],
    );
    let submission = cell_submission_batches(&yaml, &schema, Some(vec![batch]));
    let report = cell_report(&submission);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    // Only TDSTOFF is selected: TEDUR fails the `any`, FTDUR is in
    // no list. The violation is the non-empty cell at row 1 —
    // the empty cell at row 0 passes.
    assert_eq!(
        cell_rows(report.record_findings()),
        [(0, 1, "TDSTOFF".to_string())]
    );
}

/// A `dataset_name` output resolves the submission dataset's
/// declared name uppercased; unconsumed, it never projects.
#[test]
fn cell_dataset_dataset_name_output_resolves_uppercase() {
    let yaml = cell_dataset_yaml(
        &cell_outputs(&["variable_name", "dataset_name"]),
        "  all:\n    - name: variable_name\n      operator: ends_with\n      value: DUR\n      value_is_literal: true\n    - name: variable_value\n      operator: non_empty\n",
    );
    let schema = cell_text_schema(&["FTDUR"], "FTSEQN");
    let batch = cell_text_batch(&schema, vec![vec![Some("x")]]);
    let submission = cell_submission_batches(&yaml, &schema, Some(vec![batch]));
    let report = cell_report(&submission);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    let values: Vec<&crate::OutputValue> = report.record_findings()[0]
        .values()
        .iter()
        .map(|value| value.value())
        .collect();
    assert_eq!(
        values,
        [
            &crate::OutputValue::Text("FTDUR".into()),
            &crate::OutputValue::Text("CM".into()),
        ]
    );
}

/// The kind rejects non-vocabulary leaves or outputs as unsupported.
#[test]
fn cell_dataset_unsupported_shapes() {
    let value = "    - name: variable_value\n      operator: non_empty\n";
    let selector = "    - name: variable_name\n      operator: ends_with\n      value: DUR\n      value_is_literal: true\n";

    // Non-`required_variables` text-list operations are valid
    // selector sources now; the capability edge is result type
    // and grain, not the producer name.
    let yaml = cell_dataset_yaml(
        &cell_outputs(&["variable_name"]),
        &format!(
            "  all:
    - name: variable_name
      operator: is_contained_by
      value: $expected_variables
{value}"
        ),
    )
    .replace(
        "Outcome:",
        "Operations:
  - id: $expected_variables
    operator: expected_variables
Outcome:",
    );
    let load = crate::rule::yaml::parse_typed_rule(&yaml).expect("the YAML parses");
    assert!(
        load.diagnostics.is_empty(),
        "a text-list producer composes in the selector: {:?}",
        load.diagnostics
    );

    // A mixed schema/row-value comparison is a value leaf under the
    // generalized partition, not a hard-coded shape violation.
    let yaml = cell_dataset_yaml(
        &cell_outputs(&["variable_name"]),
        &format!(
            "  all:\n{selector}    - name: dataset_name\n      operator: equal_to\n      value: variable_value\n{value}"
        ),
    );
    parse_rule(&yaml);

    // A physical column outside this metadata projection is rejected.
    let yaml = cell_dataset_yaml(
        &cell_outputs(&["variable_name"]),
        &format!(
            "  all:\n{selector}    - name: variable_order_number\n      operator: non_empty\n{value}"
        ),
    );
    assert_definition_diagnostic(&yaml, "unsupported_definition", "Check");

    // A whole-table leaf has no per-cell projection semantics.
    let yaml = cell_dataset_yaml(
        &cell_outputs(&["variable_name"]),
        &format!(
            "  all:\n{selector}    - name: variable_value\n      operator: is_not_unique_set\n      value: [variable_name]\n"
        ),
    );
    assert_definition_diagnostic(&yaml, "unsupported_definition", "Check");

    // A non-vocabulary output.
    let yaml = cell_dataset_yaml(
        &cell_outputs(&["variable_data_type"]),
        &format!("  all:\n{selector}{value}"),
    );
    assert_definition_diagnostic(&yaml, "invalid_definition", "Outcome.Output Variables[0]");
}

/// A selector matching no submitted column `Skip`s —
/// `no_matching_columns` on a non-empty source, `empty_input` on
/// a zero-row one — and a missing table reports `missing_input`.
#[test]
fn cell_dataset_skips_and_missing_input() {
    let yaml = cell_dataset_yaml(
        &cell_outputs(&["variable_name"]),
        "  all:\n    - name: variable_name\n      operator: ends_with\n      value: ZZZ\n      value_is_literal: true\n    - name: variable_value\n      operator: non_empty\n",
    );
    let schema = cell_text_schema(&["FTDUR"], "FTSEQN");
    let batch = cell_text_batch(&schema, vec![vec![Some("x")]]);
    let submission = cell_submission_batches(&yaml, &schema, Some(vec![batch]));
    let report = cell_report(&submission);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "no_matching_columns");

    // Zero rows — the empty-input skip.
    let empty = cell_text_batch(&schema, vec![vec![]]);
    let submission = cell_submission_batches(&yaml, &schema, Some(vec![empty]));
    let report = cell_report(&submission);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "empty_input");

    // Missing table.
    let submission = cell_submission_batches(&yaml, &schema, None);
    let report = cell_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "missing_input");
}

/// A missing target table reports `missing_input` before any
/// scan; the selector never substitutes the schema for the rows.
#[test]
fn cell_variable_missing_input_is_incomplete() {
    let yaml = cell_variable_yaml(
        &cell_outputs(&["variable_name"]),
        "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - name: variable_value\n      operator: non_empty\n",
    );
    let schema = cell_schema();
    let submission = cell_submission_batches(&yaml, &schema, None);
    let report = cell_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "missing_input");
}

/// An explicitly pledged schema whose field list differs from the
/// loaded table reports `metadata_mismatch`.
#[test]
fn cell_variable_schema_mismatch_is_error() {
    let yaml = cell_variable_yaml(
        &cell_outputs(&["variable_name"]),
        "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - name: variable_value\n      operator: non_empty\n",
    );
    let schema = cell_schema();
    let other = Arc::new(Schema::new(vec![Field::new("OTHER", DataType::Utf8, true)]));
    let batch = RecordBatch::try_new(other.clone(), vec![text_column(vec![Some("x")])])
        .expect("the mismatched batch builds");
    let submission = cell_submission_batches(&yaml, &schema, Some(vec![batch]));
    let report = cell_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(report.diagnostic().unwrap().code, "metadata_mismatch");
}

/// A selector matching no submitted column `Skip`s —
/// `no_matching_columns` on a non-empty source, `empty_input` on
/// a zero-row one.
#[test]
fn cell_variable_no_matching_columns_skips() {
    let yaml = cell_variable_yaml(
        &cell_outputs(&["variable_name"]),
        "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Num\n      value_is_literal: true\n    - name: variable_value\n      operator: non_empty\n",
    );
    let schema = Arc::new(Schema::new(vec![Field::new("CMTRT", DataType::Utf8, true)]));
    let batch = RecordBatch::try_new(schema.clone(), vec![text_column(vec![Some("x")])])
        .expect("the batch builds");
    let submission = cell_submission_batches(&yaml, &schema, Some(vec![batch]));
    let report = cell_report(&submission);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "no_matching_columns");

    let empty = RecordBatch::try_new(schema.clone(), vec![text_column(Vec::new())])
        .expect("the empty batch builds");
    let submission = cell_submission_batches(&yaml, &schema, Some(vec![empty]));
    let report = cell_report(&submission);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "empty_input");
}

/// A selected field whose Arrow type the value leaf cannot
/// consume reports a non-success — a numeric field outside the
/// regex type family under a `Num` selector fed to
/// `matches_regex`.
#[test]
fn cell_variable_type_incompatible_selected_column() {
    let yaml = cell_variable_yaml(
        &cell_outputs(&["variable_name"]),
        "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Num\n      value_is_literal: true\n    - name: variable_value\n      operator: matches_regex\n      value: ^a\n",
    );
    let schema = Arc::new(Schema::new(vec![Field::new(
        "CMSEQN",
        DataType::Int32,
        true,
    )]));
    let batch = RecordBatch::try_new(
        schema.clone(),
        vec![Arc::new(Int32Array::from(vec![Some(1)])) as ArrayRef],
    )
    .expect("the batch builds");
    let submission = cell_submission_batches(&yaml, &schema, Some(vec![batch]));
    let report = cell_report(&submission);
    assert_ne!(report.status(), ExecutionStatus::Succeeded);
}

/// The typed extras report per selected field: `variable_data_type`
/// reads `Char`/`Num` off the Arrow type, `variable_length` the
/// Arrow `length` field metadata, `variable_value_length` the
/// cell's Unicode scalar count — `0` for empty text, `null` for
/// null cells and undeclared length.
#[test]
fn cell_variable_typed_extras() {
    let mut length_metadata = std::collections::HashMap::new();
    length_metadata.insert("length".to_string(), "8".to_string());
    let schema = Arc::new(Schema::new(vec![
        Field::new("CMTRT", DataType::Utf8, true).with_metadata(length_metadata),
        Field::new("CMORRES", DataType::Utf8, true),
    ]));
    let batch = RecordBatch::try_new(
        schema.clone(),
        vec![
            text_column(vec![Some("é"), Some("abcd"), None]),
            text_column(vec![Some(""), None, Some("x y")]),
        ],
    )
    .expect("the batch builds");
    let yaml = cell_variable_yaml(
        &cell_outputs(&[
            "variable_name",
            "variable_value",
            "variable_data_type",
            "variable_length",
            "variable_value_length",
        ]),
        "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - name: variable_value\n      operator: empty\n",
    );
    let submission = cell_submission_batches(&yaml, &schema, Some(vec![batch]));
    let report = cell_report(&submission);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
    let findings = report.record_findings();
    // `empty` cells: `CMORRES` "" row 0 and null row 1, `CMTRT`
    // null row 2 — row-major order.
    assert_eq!(
        cell_rows(findings),
        [
            (0, 0, "CMORRES".to_string()),
            (0, 1, "CMORRES".to_string()),
            (0, 2, "CMTRT".to_string()),
        ]
    );
    let first: Vec<&crate::OutputValue> = findings[0]
        .values()
        .iter()
        .map(|value| value.value())
        .collect();
    assert_eq!(
        first,
        [
            &crate::OutputValue::Text("CMORRES".into()),
            &crate::OutputValue::Text("".into()),
            &crate::OutputValue::Text("Char".into()),
            &crate::OutputValue::Null,
            &crate::OutputValue::Int64(0),
        ]
    );
    let last: Vec<&crate::OutputValue> = findings[2]
        .values()
        .iter()
        .map(|value| value.value())
        .collect();
    assert_eq!(
        last,
        [
            &crate::OutputValue::Text("CMTRT".into()),
            &crate::OutputValue::Null,
            &crate::OutputValue::Text("Char".into()),
            &crate::OutputValue::Int64(8),
            &crate::OutputValue::Null,
        ]
    );
}

/// A malformed `length` field metadata reports
/// `invalid_variable_length` only when the column is consumed.
#[test]
fn cell_variable_malformed_length() {
    let mut bad = std::collections::HashMap::new();
    bad.insert("length".to_string(), "oops".to_string());
    let schema = Arc::new(Schema::new(vec![
        Field::new("CMTRT", DataType::Utf8, true).with_metadata(bad),
    ]));
    let batch = RecordBatch::try_new(schema.clone(), vec![text_column(vec![Some("x")])])
        .expect("the batch builds");
    // Unconsumed — the malformed metadata is never parsed.
    let yaml = cell_variable_yaml(
        &cell_outputs(&["variable_name"]),
        "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - name: variable_value\n      operator: empty\n",
    );
    let submission = cell_submission_batches(&yaml, &schema, Some(vec![batch.clone()]));
    assert_eq!(
        cell_report(&submission).outcome(),
        Some(crate::CheckOutcome::Pass)
    );
    // Outputting `variable_length` consumes it.
    let yaml = cell_variable_yaml(
        &cell_outputs(&["variable_length"]),
        "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - name: variable_value\n      operator: non_empty\n",
    );
    let submission = cell_submission_batches(&yaml, &schema, Some(vec![batch]));
    let report = cell_report(&submission);
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    assert_eq!(report.diagnostic().unwrap().code, "invalid_variable_length");
}

/// A zero-row source whose selector does match still `Skip`s —
/// the scan machinery reports `empty_input` because no cell ever
/// scanned.
#[test]
fn cell_variable_zero_rows_with_matching_column_skips() {
    let yaml = cell_variable_yaml(
        &cell_outputs(&["variable_name"]),
        "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - name: variable_value\n      operator: non_empty\n",
    );
    let schema = Arc::new(Schema::new(vec![Field::new("CMTRT", DataType::Utf8, true)]));
    let empty = RecordBatch::try_new(schema.clone(), vec![text_column(Vec::new())])
        .expect("the empty batch builds");
    let submission = cell_submission_batches(&yaml, &schema, Some(vec![empty]));
    let report = cell_report(&submission);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "empty_input");
}

/// Multiple datatype selectors intersect — a `Char`+`Num`
/// conjunction matches no field at all.
#[test]
fn cell_variable_multiple_selectors_intersect() {
    let yaml = cell_variable_yaml(
        &cell_outputs(&["variable_name"]),
        "  all:\n    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n    - name: variable_data_type\n      operator: equal_to\n      value: Num\n      value_is_literal: true\n    - name: variable_value\n      operator: non_empty\n",
    );
    let schema = Arc::new(Schema::new(vec![Field::new("CMTRT", DataType::Utf8, true)]));
    let batch = RecordBatch::try_new(schema.clone(), vec![text_column(vec![Some("x")])])
        .expect("the batch builds");
    let submission = cell_submission_batches(&yaml, &schema, Some(vec![batch]));
    let report = cell_report(&submission);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Skip));
    assert_eq!(report.diagnostic().unwrap().code, "no_matching_columns");
}

/// Findings keep the original row coordinates across batch
/// boundaries and order row-major within each batch — by row,
/// then schema field position.
#[test]
fn cell_variable_multi_batch_coordinates() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("CMTRT", DataType::Utf8, true),
        Field::new("CMSTDTC", DataType::Utf8, true),
    ]));
    let make_batch = |cmtrt: Vec<Option<&str>>, cmstdtc: Vec<Option<&str>>| {
        RecordBatch::try_new(
            schema.clone(),
            vec![text_column(cmtrt), text_column(cmstdtc)],
        )
        .expect("the batch builds")
    };
    let first = make_batch(
        vec![Some("ok"), Some(" lead")],
        vec![Some("ok"), Some("ok")],
    );
    let second = make_batch(
        vec![Some("ok"), Some("ok")],
        vec![Some(" lead"), Some("ok")],
    );
    let yaml = SYNTH_PIPE_WHITESPACE;
    let submission = cell_submission_batches(&yaml, &schema, Some(vec![first, second]));
    let report = cell_report(&submission);
    assert_eq!(
        report.status(),
        ExecutionStatus::Succeeded,
        "diagnostic: {:?}",
        report.diagnostic()
    );
    let findings = report.record_findings();
    assert_eq!(
        cell_rows(findings),
        [(0, 1, "CMTRT".to_string()), (1, 2, "CMSTDTC".to_string()),]
    );
}

/// Two selected fields in one batch order row-major: same-row
/// findings follow schema field order, not scan order.
#[test]
fn cell_variable_row_major_order_across_fields() {
    let schema = Arc::new(Schema::new(vec![
        Field::new("CMTRT", DataType::Utf8, true),
        Field::new("CMSTDTC", DataType::Utf8, true),
    ]));
    let batch = RecordBatch::try_new(
        schema.clone(),
        vec![
            text_column(vec![Some(" lead"), Some("ok")]),
            text_column(vec![Some("ok"), Some(" lead")]),
        ],
    )
    .expect("the batch builds");
    let yaml = SYNTH_PIPE_WHITESPACE;
    let submission = cell_submission_batches(&yaml, &schema, Some(vec![batch]));
    let report = cell_report(&submission);
    let findings = report.record_findings();
    assert_eq!(
        cell_rows(findings),
        [(0, 0, "CMTRT".to_string()), (0, 1, "CMSTDTC".to_string()),]
    );
}

/// The narrow adoption boundary: operations, grouping, non-Record
/// sensitivity, selector-less and value-leaf-less checks,
/// unrecognized value leaves, nested boolean subtrees, and
/// Selector-less and selector-only Record checks are adopted; the
/// inert non-Group grouping key is neither executed nor validated.
/// Malformed shapes and out-of-vocabulary outputs reject at the
/// definition boundary.
#[test]
fn cell_variable_check_shapes_and_inert_grouping() {
    let schema = cell_schema();
    let batch = cell_batch(&schema, vec![Some("x"), None]);
    let sel = "    - name: variable_data_type\n      operator: equal_to\n      value: Char\n      value_is_literal: true\n";
    let leaf = "    - name: variable_value\n      operator: non_empty\n";
    let selectorless_rows = vec![
        (0, 0, "CMTRT".to_string()),
        (0, 0, "CMSTDTC".to_string()),
        (0, 0, "CMSEQN".to_string()),
        (0, 1, "CMSTDTC".to_string()),
        (0, 1, "CMSEQN".to_string()),
    ];
    let selector_only_rows = vec![
        (0, 0, "CMTRT".to_string()),
        (0, 0, "CMSTDTC".to_string()),
        (0, 1, "CMTRT".to_string()),
        (0, 1, "CMSTDTC".to_string()),
    ];

    for (check, expected) in [
        (format!("  all:\n{leaf}"), selectorless_rows),
        (format!("  all:\n{sel}"), selector_only_rows),
    ] {
        let yaml = cell_variable_yaml(&cell_outputs(&["variable_name"]), &check);
        for yaml in [
            yaml.clone(),
            yaml.replace(
                "Outcome:",
                "Grouping_Variables: [NOFIELD, NOFIELD]\nOutcome:",
            ),
        ] {
            let submission = cell_submission_batches(&yaml, &schema, Some(vec![batch.clone()]));
            let report = cell_report(&submission);
            assert_eq!(
                report.status(),
                ExecutionStatus::Succeeded,
                "diagnostic: {:?}",
                report.diagnostic()
            );
            assert_eq!(report.outcome(), Some(crate::CheckOutcome::Fail));
            assert_eq!(cell_rows(report.record_findings()), expected);
        }
    }

    // Ordering operators and nested Boolean subtrees are ordinary
    // value predicates under the generalized partition.
    for check in [
        format!(
            "  all:\n{sel}    - name: variable_value\n      operator: less_than\n      value: x\n      value_is_literal: true\n"
        ),
        format!(
            "  all:\n{sel}    - any:\n        - name: variable_value\n          operator: non_empty\n        - name: variable_value\n          operator: empty\n"
        ),
    ] {
        let yaml = cell_variable_yaml(&cell_outputs(&["variable_name"]), &check);
        parse_rule(&yaml);
    }

    // An out-of-vocabulary output is not adopted.
    let yaml = cell_variable_yaml(
        &cell_outputs(&["dataset_name"]),
        &format!("  all:\n{sel}{leaf}"),
    );
    assert_definition_diagnostic(&yaml, "invalid_definition", "Outcome.Output Variables[0]");

    // `Sensitivity: Dataset` is not adopted.
    let yaml = cell_variable_yaml(
        &cell_outputs(&["variable_name"]),
        &format!("  all:\n{sel}{leaf}"),
    )
    .replace("Sensitivity: Record", "Sensitivity: Dataset");
    assert_definition_diagnostic(&yaml, "unsupported_definition", "Sensitivity");

    // Rowspace-independent set operations are adopted even in the
    // Record form.
    let yaml = cell_variable_yaml(
        &cell_outputs(&["variable_name"]),
        &format!("  all:\n{sel}{leaf}"),
    )
    .replace(
        "Outcome:",
        "Operations:\n  - id: $vars\n    operator: distinct\n    name: CMTRT\nOutcome:",
    );
    parse_rule(&yaml);
}

/// A target `variable_is_null` scan distinguishes a missing column
/// (truthfully null-only input) from a missing table body: the body
/// absence makes the scalar indeterminate and the consuming check skips
/// instead of failing or reporting `missing_input`.
#[test]
fn variable_is_null_missing_target_is_indeterminate() {
    let yaml = r#"Core: {Id: NULLTEST, Status: Draft, Version: '1'}
Description: a test rule
Executability: Fully Executable
Authorities:
  - Organization: CDISC
Rule Type: Record Data
Check:
  all:
    - name: $null
      operator: equal_to
      value: true
Operations:
  - id: $null
    operator: variable_is_null
    name: A
  - id: $names
    operator: dataset_names
Outcome:
  Message: null-only
  Output Variables: [$null]
Sensitivity: Dataset
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
"#;
    let schema = Arc::new(Schema::new(vec![Field::new("A", DataType::Utf8, true)]));
    let entries = [crate::DatasetEntry::new("ds-id")
        .with_name("DS")
        .with_domain("DS")
        .with_kind(crate::DatasetKind::Regular)
        .with_schema(&schema)];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let rule = parse_rule(yaml);
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        |_| -> Result<Option<Vec<RecordBatch>>, std::convert::Infallible> { Ok(None) },
    )
    .unwrap();
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Succeeded);
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Skip));
    assert_ne!(report.diagnostic().map(|d| d.code), Some("missing_input"));

    let batches =
        vec![RecordBatch::try_new(schema.clone(), vec![text_column(vec![Some("0")])]).unwrap()];
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &crate::reference::define_xml::ReferenceData::new(),
        &Budget::default(),
        move |_| -> Result<Option<Vec<RecordBatch>>, std::convert::Infallible> {
            Ok(Some(batches.clone()))
        },
    )
    .unwrap();
    let report = &submission.reports()[0];
    assert_eq!(report.outcome(), Some(crate::CheckOutcome::Pass));
}

fn class_probe_submission(
    entry: crate::DatasetEntry<'_>,
    references: &crate::reference::define_xml::ReferenceData,
    scoped_class: &str,
) -> crate::SubmissionReport {
    let yaml = format!(
        r#"Authorities:
  - Organization: CDISC
    Standards: []
Core: {{Id: CORE-999998, Status: Published, Version: '1'}}
Description: class inference probe
Executability: Fully Executable
Check:
  all:
    - name: LB
      operator: exists
    - name: ZZ
      operator: not_exists
Outcome:
  Message: probe
  Output Variables: [LB]
Rule Type: Domain Presence Check
Scope:
  Classes: {{Include: [{scoped_class}]}}
  Domains: {{Include: [ALL]}}
Sensitivity: Dataset
"#
    );
    let rule = parse_rule(&yaml);
    let entries = [entry];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    evaluate_submission(
        &rule,
        &inventory,
        references,
        &Budget::default(),
        never_load,
    )
    .unwrap()
}

fn class_probe_outcome(
    entry: crate::DatasetEntry<'_>,
    references: &crate::reference::define_xml::ReferenceData,
    scoped_class: &str,
) -> Option<crate::CheckOutcome> {
    class_probe_submission(entry, references, scoped_class).reports()[0].outcome()
}

#[test]
fn dataset_class_inference_uses_library_only_when_references_exist() {
    let empty = crate::reference::define_xml::ReferenceData::new();
    let entry = crate::DatasetEntry::new("lb.xpt")
        .with_name("LB")
        .with_domain("LB");
    assert_eq!(
        class_probe_outcome(entry, &empty, "FINDINGS"),
        Some(crate::CheckOutcome::Skip),
        "no Define or Library means no class completion"
    );

    let references = library_references();
    assert_ne!(
        class_probe_outcome(entry, &references, "FINDINGS"),
        Some(crate::CheckOutcome::Skip),
        "the Library IG domain supplies FINDINGS"
    );
    let custom = crate::DatasetEntry::new("xx.xpt")
        .with_name("XX")
        .with_domain("XX");
    assert_eq!(
        class_probe_outcome(custom, &references, "FINDINGS"),
        Some(crate::CheckOutcome::Skip),
        "a custom domain absent from the Library remains unset"
    );
    let explicit = crate::DatasetEntry::new("lb.xpt")
        .with_name("LB")
        .with_domain("LB")
        .with_class("SPECIAL PURPOSE");
    assert_eq!(
        class_probe_outcome(explicit, &references, "FINDINGS"),
        Some(crate::CheckOutcome::Skip),
        "explicit class metadata wins over Library inference"
    );
}

#[test]
fn dataset_class_inference_normalizes_define_class_before_library() {
    let xml = r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
<ItemGroupDef OID="IG.DM" Name="DM" def:Class="Special-Purpose"/>
</MetaDataVersion></Study></ODM>"#;
    let define = crate::DefineMetadata::from_xml(xml, None, None, &Budget::default()).unwrap();
    let references = crate::reference::define_xml::ReferenceData::new().with_define(define);
    let entry = crate::DatasetEntry::new("dm.xpt")
        .with_name("DM")
        .with_domain("DM");
    assert_ne!(
        class_probe_outcome(entry, &references, "SPECIAL PURPOSE"),
        Some(crate::CheckOutcome::Skip),
        "Special-Purpose normalizes to the canonical scope spelling"
    );
}

const MULTI_IG_PIPELINE_DEFINE_XML: &str = r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
<def:Standards>
  <def:Standard OID="STD.1" Name="STDTMIG" Type="IG" Version="3.4"/>
  <def:Standard OID="STD.2" Name="SDTMIG-MD" Type="IG" Version="1.0"/>
</def:Standards>
<ItemGroupDef OID="IG.DM" Name="DM" def:StandardOID="STD.1"/>
<ItemGroupDef OID="IG.MD" Name="MD" def:StandardOID="STD.2"/>
</MetaDataVersion></Study></ODM>"#;

const MULTI_IG_PIPELINE_SDTM_JSON: &str = r#"{
    "version": "3.4",
    "_links": {"self": {"href": "/mdr/sdtmig/3-4"}},
    "classes": [{
        "name": "Special-Purpose",
        "ordinal": "1",
        "datasets": [{
            "name": "DM",
            "ordinal": "1",
            "label": "Demographics",
            "datasetVariables": [{"name": "STUDYID", "ordinal": "1", "core": "Req"}]
        }]
    }]
}"#;

const MULTI_IG_PIPELINE_MD_JSON: &str = r#"{
    "version": "1.0",
    "_links": {"self": {"href": "/mdr/sdtmig-md/1-0"}},
    "classes": [{
        "name": "Findings",
        "ordinal": "1",
        "datasets": [{
            "name": "MD",
            "ordinal": "1",
            "label": "Device Measurements",
            "datasetVariables": [{"name": "MDTEST", "ordinal": "1", "core": "Req"}]
        }]
    }]
}"#;

fn multi_ig_pipeline_libraries() -> (
    crate::LibraryMetadata,
    crate::LibraryMetadata,
    crate::DefineMetadata,
) {
    let define = crate::DefineMetadata::from_xml(
        MULTI_IG_PIPELINE_DEFINE_XML,
        None,
        None,
        &Budget::default(),
    )
    .unwrap();
    let default = crate::LibraryMetadata::from_json(
        "sdtmig",
        "3.4",
        MULTI_IG_PIPELINE_SDTM_JSON,
        None,
        &Budget::default(),
    )
    .unwrap();
    let additional = crate::LibraryMetadata::from_json(
        "sdtmig-md",
        "1.0",
        MULTI_IG_PIPELINE_MD_JSON,
        None,
        &Budget::default(),
    )
    .unwrap();
    (default, additional, define)
}

fn library_probe_rule() -> crate::rule::ir::TypedRule {
    parse_rule(
        r#"Authorities:
  - Organization: CDISC
    Standards: []
Core: {Id: CORE-999997, Status: Published, Version: '1'}
Description: library probe
Executability: Fully Executable
Rule Type: Variable Metadata Check against Library Metadata
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Check:
  all:
    - name: library_variable_name
      operator: empty
Outcome:
  Message: every variable resolves in the table-selected IG
  Output Variables: [library_variable_name]
"#,
    )
}

fn library_probe_submission(
    references: &crate::reference::define_xml::ReferenceData,
) -> crate::SubmissionReport {
    let dm_schema = library_schema(&[("STUDYID", DataType::Utf8, None)]);
    let md_schema = library_schema(&[("MDTEST", DataType::Utf8, None)]);
    let entries = [
        crate::DatasetEntry::new("dm.xpt")
            .with_name("DM")
            .with_domain("DM")
            .with_schema(&dm_schema),
        crate::DatasetEntry::new("md.xpt")
            .with_name("MD")
            .with_domain("MD")
            .with_schema(&md_schema),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let rule = library_probe_rule();
    evaluate_submission(
        &rule,
        &inventory,
        references,
        &Budget::default(),
        never_load,
    )
    .unwrap()
}

#[test]
fn variable_metadata_uses_each_tables_define_selected_ig() {
    let (default, additional, define) = multi_ig_pipeline_libraries();
    let references = crate::reference::define_xml::ReferenceData::new()
        .with_define(define)
        .with_library(default)
        .with_additional_library(additional)
        .unwrap();
    let submission = library_probe_submission(&references);
    assert_eq!(submission.reports().len(), 2);
    for report in submission.reports() {
        assert_eq!(
            report.status(),
            ExecutionStatus::Succeeded,
            "diagnostic: {:?}",
            report.diagnostic()
        );
        assert_eq!(
            report.outcome(),
            Some(crate::CheckOutcome::Pass),
            "{} resolved no variable in its table-selected IG: {:?}",
            report.dataset_id(),
            report
                .variable_findings()
                .first()
                .map(|finding| finding.values()[0].value())
        );
    }
}

#[test]
fn missing_referenced_ig_falls_back_to_default_or_reports_missing_library() {
    let (default, _additional, define) = multi_ig_pipeline_libraries();
    let fallback = crate::reference::define_xml::ReferenceData::new()
        .with_define(define)
        .with_library(default);
    let submission = library_probe_submission(&fallback);
    assert_eq!(
        submission.reports()[1].status(),
        ExecutionStatus::Succeeded,
        "the default library is the fallback even when the MD variables do not resolve"
    );
    assert_eq!(
        submission.reports()[1].outcome(),
        Some(crate::CheckOutcome::Fail)
    );

    let (_, _, define) = multi_ig_pipeline_libraries();
    let missing = crate::reference::define_xml::ReferenceData::new().with_define(define);
    let submission = library_probe_submission(&missing);
    let report = &submission.reports()[1];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a missing-library diagnostic");
    assert_eq!(diagnostic.code, "missing_library");
    assert!(
        diagnostic.message.contains("sdtmig-md") && diagnostic.message.contains("1.0"),
        "the diagnostic names the referenced normalized key: {}",
        diagnostic.message
    );
}

#[test]
fn per_table_define_ig_controls_dataset_class_completion() {
    let (default, additional, define) = multi_ig_pipeline_libraries();
    let references = crate::reference::define_xml::ReferenceData::new()
        .with_define(define)
        .with_library(default)
        .with_additional_library(additional)
        .unwrap();
    let dm = crate::DatasetEntry::new("dm.xpt")
        .with_name("DM")
        .with_domain("DM");
    let md = crate::DatasetEntry::new("md.xpt")
        .with_name("MD")
        .with_domain("MD");
    assert_eq!(
        class_probe_outcome(dm, &references, "FINDINGS"),
        Some(crate::CheckOutcome::Skip),
        "DM follows the default SDTMIG SPECIAL PURPOSE class"
    );
    assert_ne!(
        class_probe_outcome(md, &references, "FINDINGS"),
        Some(crate::CheckOutcome::Skip),
        "MD follows its def:StandardOID-selected SDTMIG-MD FINDINGS class"
    );
}

fn inferred_class(
    entry: crate::DatasetEntry<'_>,
    references: &crate::reference::define_xml::ReferenceData,
) -> Option<String> {
    crate::reference::metadata::effective_dataset_class(entry, references)
        .unwrap()
        .map(|class| class.into_owned())
}

#[test]
fn dataset_class_inference_covers_supplemental_ap_and_linked_model_rules() {
    let ig = r#"{
        "version": "3.4",
        "_links": {
            "self": {"href": "/mdr/sdtmig/3-4"},
            "model": {"href": "/mdr/sdtm/2-0"}
        },
        "classes": [{
            "name": "Special-Purpose",
            "ordinal": "1",
            "datasets": [{
                "name": "SUPPQUAL",
                "ordinal": "1",
                "datasetVariables": []
            }]
        }]
    }"#;
    let model = r#"{
        "version": "2.0",
        "_links": {"self": {"href": "/mdr/sdtm/2-0"}},
        "classes": [{"name": "Special-Purpose", "ordinal": "1"}],
        "datasets": [{
            "name": "DM",
            "ordinal": "1",
            "datasetVariables": [],
            "_links": {"parentClass": {"title": "Special-Purpose"}}
        }]
    }"#;
    let library =
        crate::LibraryMetadata::from_json("sdtmig", "3.4", ig, Some(model), &Budget::default())
            .unwrap();
    let references = crate::reference::define_xml::ReferenceData::new().with_library(library);

    let supplemental = crate::DatasetEntry::new("supplb.xpt")
        .with_name("SUPPLB")
        .with_domain("SUPPLB");
    assert_eq!(
        inferred_class(supplemental, &references),
        Some("SPECIAL PURPOSE".to_string()),
        "SUPP-- resolves through SUPPQUAL"
    );

    let model_only = crate::DatasetEntry::new("dm.xpt")
        .with_name("DM")
        .with_domain("DM");
    assert_eq!(
        inferred_class(model_only, &references),
        Some("SPECIAL PURPOSE".to_string()),
        "a domain absent from the IG resolves through the linked model"
    );

    let ap = crate::DatasetEntry::new("apdm.xpt")
        .with_name("APDM")
        .with_domain("APDM")
        .with_kind(crate::DatasetKind::AssociatedPersons)
        .with_parent_domain("DM");
    assert_eq!(
        inferred_class(ap, &references),
        Some("SPECIAL PURPOSE".to_string()),
        "AP-- falls back to its parent domain through the model"
    );
}

#[test]
fn conflicting_item_group_oid_is_a_metadata_error_during_class_completion() {
    let xml = r#"<ODM xmlns="http://www.cdisc.org/ns/odm/v1.3" xmlns:def="http://www.cdisc.org/ns/def/v2.1">
<Study OID="S1"><MetaDataVersion OID="M1" def:DefineVersion="2.1.0">
<ItemGroupDef OID="IG.DM" Name="DM" def:Class="Special-Purpose"/>
</MetaDataVersion></Study></ODM>"#;
    let define = crate::DefineMetadata::from_xml(xml, None, None, &Budget::default()).unwrap();
    let references = crate::reference::define_xml::ReferenceData::new().with_define(define);
    let schema = Arc::new(
        Schema::new(Vec::<Field>::new()).with_metadata(HashMap::from([(
            "itemGroupOID".to_string(),
            "IG.OTHER".to_string(),
        )])),
    );
    let entry = crate::DatasetEntry::new("dm.xpt")
        .with_name("DM")
        .with_domain("DM")
        .with_item_group_oid("IG.DM")
        .with_schema(&schema);
    let submission = class_probe_submission(entry, &references, "SPECIAL PURPOSE");
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Error);
    assert_eq!(
        report.diagnostic().map(|diagnostic| diagnostic.code),
        Some("metadata_mismatch")
    );
}

#[test]
fn define_library_metadata_uses_each_tables_define_selected_ig() {
    let yaml = r#"Authorities:
  - Organization: CDISC
    Standards: []
Core: {Id: CORE-999996, Status: Published, Version: '1'}
Description: define-library probe
Executability: Fully Executable
Rule Type: Variable Metadata Check against Define XML and Library Metadata
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Check:
  all:
    - name: library_variable_name
      operator: empty
Outcome:
  Message: unresolved library variable
  Output Variables: [library_variable_name]
"#;
    let (default, additional, define) = multi_ig_pipeline_libraries();
    let references = crate::reference::define_xml::ReferenceData::new()
        .with_define(define)
        .with_library(default)
        .with_additional_library(additional)
        .unwrap();
    let dm_schema = library_schema(&[("STUDYID", DataType::Utf8, None)]);
    let md_schema = library_schema(&[("MDTEST", DataType::Utf8, None)]);
    let entries = [
        crate::DatasetEntry::new("dm.xpt")
            .with_name("DM")
            .with_domain("DM")
            .with_schema(&dm_schema),
        crate::DatasetEntry::new("md.xpt")
            .with_name("MD")
            .with_domain("MD")
            .with_schema(&md_schema),
    ];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let rule = parse_rule(yaml);
    let submission = evaluate_submission(
        &rule,
        &inventory,
        &references,
        &Budget::default(),
        never_load,
    )
    .unwrap();
    for report in submission.reports() {
        assert_eq!(
            (report.status(), report.outcome()),
            (ExecutionStatus::Succeeded, Some(crate::CheckOutcome::Pass)),
            "{} did not resolve through its table-selected IG: {:?}",
            report.dataset_id(),
            report.diagnostic()
        );
    }
}

#[test]
fn valid_codelist_dates_missing_table_ig_is_a_missing_library() {
    let yaml = r#"Authorities:
  - Organization: CDISC
    Standards: []
Core: {Id: CORE-999995, Status: Published, Version: '1'}
Description: valid dates probe
Executability: Fully Executable
Rule Type: Record Data
Sensitivity: Record
Scope:
  Classes: {Include: [ALL]}
  Domains: {Include: [ALL]}
Check:
  all:
    - name: TSVCDVER
      operator: is_not_contained_by
      value: $valid_dates
Operations:
  - id: $valid_dates
    operator: valid_codelist_dates
Outcome:
  Message: not a published date
  Output Variables: [TSVCDVER]
"#;
    let (_, _, define) = multi_ig_pipeline_libraries();
    let references = crate::reference::define_xml::ReferenceData::new()
        .with_define(define)
        .with_ct_catalog(vec![
            crate::CtPackageId::parse("sdtmct-2024-01-01").unwrap(),
        ]);
    let entries = [crate::DatasetEntry::new("md.xpt")
        .with_name("MD")
        .with_domain("MD")];
    let inventory = crate::core::dataset::Inventory::from_entries(&entries).unwrap();
    let submission = evaluate_submission(
        &parse_rule(yaml),
        &inventory,
        &references,
        &Budget::default(),
        never_load,
    )
    .unwrap();
    let report = &submission.reports()[0];
    assert_eq!(report.status(), ExecutionStatus::Incomplete);
    let diagnostic = report.diagnostic().expect("a missing-library diagnostic");
    assert_eq!(diagnostic.code, "missing_library");
    assert!(
        diagnostic.message.contains("sdtmig-md") && diagnostic.message.contains("1.0"),
        "the diagnostic names the referenced normalized key: {}",
        diagnostic.message
    );
}

#[test]
fn domain_presence_table_read_classification_uses_ir_properties() {
    let source = || TableSource {
        domain: None,
        filter: Vec::new(),
        group: Vec::new(),
    };
    let dictionary_lookup = || crate::rule::ir::DictionaryLookupFields {
        name: "A".to_string(),
        dictionary_type: crate::ExternalDictionaryType::Meddra,
        term_type: Some("PT".to_string()),
        case_sensitive: true,
    };
    let table_reading = vec![
        OperationKind::VariableIsNull {
            name: "A".to_string(),
            source: source(),
        },
        OperationKind::SplitBy {
            name: "A".to_string(),
            delimiter: ",".to_string(),
        },
        OperationKind::ValidExternalDictionaryCode(dictionary_lookup()),
        OperationKind::ValidExternalDictionaryValue(dictionary_lookup()),
        OperationKind::Map {
            entries: Vec::new(),
        },
        OperationKind::ColumnOrder,
        OperationKind::Count {
            name: None,
            source: source(),
        },
    ];
    for kind in table_reading {
        assert!(
            domain_presence::domain_presence_operation_reads_table(&kind),
            "{kind:?} reads a table"
        );
    }

    let metadata_only = vec![
        OperationKind::VariableExists {
            name: "A".to_string(),
            domain: None,
        },
        OperationKind::DatasetNames,
        OperationKind::DomainLabel,
        OperationKind::Max(crate::rule::ir::MaxTarget::GroupedCount {
            count_id: "$count".to_string(),
        }),
    ];
    for kind in metadata_only {
        assert!(
            !domain_presence::domain_presence_operation_reads_table(&kind),
            "{kind:?} is metadata-only"
        );
    }
}
