# String operators

> Text-based operations including regex pattern matching, substring operations, prefix/suffix comparisons, and string length validations.

**Engine behavior:** the `matches_regex` family also accepts supported numeric columns by converting cells to decimal text. Fixed-affix, length, and substring checks require text columns. Invalid or unsupported regular expressions are rejected before row evaluation.

## does_not_equal_string_part

> Complement of `equals_string_part`. Also has the optional parameter 'type_insensitive'.

**Engine behavior:** see [`equals_string_part`](#equals_string_part) for the shared `type_insensitive` behavior.

**Example**

```{case} operators.does_not_equal_string_part
```

## equals_string_part

> True if the value in `name` equals the part of `value` extracted by `regex`.

**Engine behavior:** with `type_insensitive`, numeric cells can also be compared with the extracted text. `true` compares the text representations, while `numeric` compares numerically. Two unconvertible texts compare equal to each other but not to valid numbers. Null, empty, and non-finite cells pass for both string-part operators.

**Example**

```{case} operators.equals_string_part
```

### Example: `type_insensitive: numeric`

```{case} string_checks.equals_string_part_type_insensitive_numeric
```

## matches_regex

> Regular Expression value matching
>
> - Determine if each string starts with a match of a regular expression. Refer to this pandas documentation: https://pandas.pydata.org/docs/reference/api/pandas.Series.str.match.html
> - To "search" for a regex within the entire text, prefix the regex with `.*` and do not use anchors `^` , `$`
> - To do a "fullmatch" of a regex with the entire text, suffix the regex with an anchor `$` and do not prefix the regex with `.*`
> - For syntax guide, refer to this Python documentation: [Regular Expression HOWTO](https://docs.python.org/3/howto/regex.html).
> - Suggestion for an on-line regular expression logic. tester: https://regex101.com, choose the Python dialect.
> - For regex token visualization, try https://www.debuggex.com.
>
> > --DOSTXT value is non-numeric
>
> ```yaml
> - name: --DOSTXT
>   operator: matches_regex
>   value: ^\d*\.?\d*$
> ```

**Example**

```{case} regex.matches_regex
```

## not_matches_regex

> Complement of `matches_regex`
>
> > --TESTCD <= 8 chars and contains only letters, numbers, and underscores and can not start with a number
>
> ```yaml
> - name: --TESTCD
>   operator: not_matches_regex
>   value: ^[A-Z_][A-Z0-9_]{0,7}$
> ```

**Example**

```{case} regex.not_matches_regex
```

## matches_regex_case_insensitive

> Same as `matches_regex`, but the regular expression in `value` is matched without regard to case
>
> > --TESTCD contains only letters (any case)
>
> ```yaml
> - name: --TESTCD
>   operator: matches_regex_case_insensitive
>   value: ^[A-Z]+$
> ```

**Example**

```{case} regex.matches_regex_case_insensitive
```

## not_matches_regex_case_insensitive

> Complement of `matches_regex_case_insensitive`
>
> > --TESTCD contains characters other than letters (any case)
>
> ```yaml
> - name: --TESTCD
>   operator: not_matches_regex_case_insensitive
>   value: ^[A-Z]+$
> ```

**Example**

```{case} regex.not_matches_regex_case_insensitive
```

## prefix_matches_regex

> True if the `prefix` number of characters beginning a string in `name` match a regular expression in `value`
>
> ```yaml
> - name: DOMAIN
>   operator: prefix_matches_regex
>   prefix: 2
>   value: (AP|ap)
> ```

**Example**

```{case} regex.prefix_matches_regex
```

## not_prefix_matches_regex

> Complement of `prefix_matches_regex`

**Example**

```{case} regex.not_prefix_matches_regex
```

## prefix_matches_regex_case_insensitive

> True if the `prefix` number of characters beginning a string in `name` match a regular expression in `value`, matched without regard to case
>
> > Dataset name begins with 'AP' or 'FA' (any case)
>
> ```yaml
> - name: dataset_name
>   operator: prefix_matches_regex_case_insensitive
>   prefix: 2
>   value: (AP|FA)
> ```

**Example**

```{case} regex.prefix_matches_regex_case_insensitive
```

## not_prefix_matches_regex_case_insensitive

> Complement of `prefix_matches_regex_case_insensitive`
>
> > Dataset name does not begin with 'AP' or 'FA' (any case)
>
> ```yaml
> - name: dataset_name
>   operator: not_prefix_matches_regex_case_insensitive
>   prefix: 2
>   value: (AP|FA)
> ```

**Example**

```{case} regex.not_prefix_matches_regex_case_insensitive
```

## suffix_matches_regex

> True if the `suffix` number of characters ending a string in `name` match a regular expression in `value`
>
> > QNAM ends with numbers
>
> ```yaml
> - name: "QNAM"
>   operator: "suffix_matches_regex"
>   suffix: 2
>   value: "\d\d"
> ```

**Example**

```{case} regex.suffix_matches_regex
```

## not_suffix_matches_regex

> Complement of `suffix_matches_regex`
>
> > QNAM does not end with numbers
>
> ```yaml
> - name: "QNAM"
>   operator: "not_suffix_matches_regex"
>   suffix: 2
>   value: "\d\d"
> ```

**Example**

```{case} regex.not_suffix_matches_regex
```

## suffix_matches_regex_case_insensitive

> True if the `suffix` number of characters ending a string in `name` match a regular expression in `value`, matched without regard to case
>
> > QSPARM ends with 'ab' (any case)
>
> ```yaml
> - name: "QSPARM"
>   operator: "suffix_matches_regex_case_insensitive"
>   suffix: 2
>   value: "ab"
> ```

**Example**

```{case} regex.suffix_matches_regex_case_insensitive
```

## not_suffix_matches_regex_case_insensitive

> Complement of `suffix_matches_regex_case_insensitive`
>
> > QSPARM does not end with 'ab' (any case)
>
> ```yaml
> - name: "QSPARM"
>   operator: "not_suffix_matches_regex_case_insensitive"
>   suffix: 2
>   value: "ab"
> ```

**Example**

```{case} regex.not_suffix_matches_regex_case_insensitive
```

## starts_with

> Substring matching
>
> > DOMAIN beginning with 'AP'
>
> ```yaml
> - name: "DOMAIN"
>   operator: "starts_with"
>   value: "AP"
> ```

**Example**

```{case} string_checks.starts_with
```

## ends_with

> Substring matching
>
> > DOMAIN ending with 'FOOBAR'
>
> ```yaml
> - name: "DOMAIN"
>   operator: "ends_with"
>   value: "FOOBAR"
> ```

**Example**

```{case} string_checks.ends_with
```

## prefix_equal_to

> True if the `prefix` number of characters starting a string in `name` match the string in `value`

**Example**

```{case} operators.prefix_equal_to
```

## prefix_not_equal_to

> Complement of `prefix_equal_to`

**Example**

```{case} operators.prefix_not_equal_to
```

## suffix_equal_to

> True if the `suffix` number of characters ending a string in `name` match the string in `value`
>
> ```yaml
> - name: dataset_name
>   operator: suffix_equal_to
>   prefix: 2
>   value: DOMAIN
> ```

**Example**

```{case} operators.suffix_equal_to
```

## suffix_not_equal_to

> Complement of `suffix_equal_to`

**Example**

```{case} operators.suffix_not_equal_to
```

## contains

**Engine behavior:** the search pattern is a LIKE pattern over text cells. Either side may be a text-producing operation `$id`: scalar text broadcasts to every row, while grouped or row-aligned text is projected row-wise. Thus `$mapped contains "text"` and `col contains $mapped` are both supported; collection-valued operation ids keep their separate exact set-membership forms.

> Will return True if the value in `value` is contained within the collection/iterable in the target column, or if there's an exact match for non-iterable data.
>
> The operator checks if every value in a column is a list or set. If yes, it compares row-by-row. If any value is blank or a different type (like a string or number), it compares each value against the entire column instead.
>
> Example:
>
> ```yaml
> - name: "--TOXGR" # Column containing lists like ['GRADE', 'SEVERITY', 'ONSET']
>   operator: "contains"
>   value: "GRADE" # True if 'GRADE' is an element in the list
> ```

**Example**

```{case} string_checks.contains
```

## does_not_contain

**Engine behavior:** this is the exact complement of `contains` and accepts the same text-producing operation `$id` on either side.

> Complement of `contains`. Returns True when the value is NOT contained within the target collection.
>
> ```yaml
> - name: "--TOXGR"
>   operator: "does_not_contain"
>   value: "GRADE" # True if 'GRADE' is NOT an element in the list
> ```

**Example**

```{case} string_checks.does_not_contain
```

## contains_case_insensitive

**Engine behavior:** applies the same LIKE and text-producing operation `$id` forms as `contains`, with Unicode lowercase folding on both sides.

> Case-insensitive complement form of `contains`.

**Example**

```{case} string_checks.contains_case_insensitive
```

## does_not_contain_case_insensitive

**Engine behavior:** this is the exact complement of `contains_case_insensitive` and accepts the same text-producing operation `$id` on either side.

> Complement of `contains_case_insensitive`.

**Example**

```{case} string_checks.does_not_contain_case_insensitive
```

## is_not_substring_of

**Example**

```{case} string_checks.is_not_substring_of
```

## longer_than

> Length comparison
>
> > SETCD value length > 8
>
> ```yaml
> - name: "SETCD"
>   operator: "longer_than"
>   value: 8
> ```

**Example**

```{case} string_checks.longer_than
```

## longer_than_or_equal_to

> Length comparison — `longer_than` with the boundary included.
>
> ```yaml
> - name: "SETCD"
>   operator: "longer_than_or_equal_to"
>   value: 8
> ```

**Example**

```{case} string_checks.longer_than_or_equal_to
```

## shorter_than

> Length comparison
>
> > SETCD value length < 9
>
> ```yaml
> - name: "SETCD"
>   operator: "shorter_than"
>   value: 9
> ```

**Example**

```{case} string_checks.shorter_than
```

## shorter_than_or_equal_to

> Length comparison
>
> > TSVAL value length <= 200
>
> ```yaml
> - name: "TSVAL"
>   operator: "shorter_than_or_equal_to"
>   value: 201
> ```

**Example**

```{case} string_checks.shorter_than_or_equal_to
```

## has_equal_length

> Length comparison
>
> > Check whether variable values has equal length of another variable.
>
> ```yaml
> - name: SEENDTC
>   operator: has_equal_length
>   value: SESTDTC
> ```

**Example**

```{case} string_checks.has_equal_length
```

## has_not_equal_length

> Complement of `has_equal_length`

**Example**

```{case} string_checks.has_not_equal_length_column
```

## is_title_case

> Validates that variable labels follow proper title case formatting rules using the titlecase PyPi library. Title case capitalizes the first word and all major words, while keeping articles (a, an, the), conjunctions (and, but, or), and prepositions (in, of, for) in lowercase unless they are the first word.

**Engine behavior:** rather than using the Python `titlecase` library, title case follows a fixed set of English capitalization rules: major words start with an uppercase letter followed by lowercase letters, minor words (`a`, `an`, `and`, `as`, `at`, `but`, `by`, `en`, `for`, `from`, `if`, `in`, `nor`, `of`, `on`, `or`, `per`, `the`, `to`, `v`, `via`, `vs`) stay lowercase except in the strong first, last, and post-colon positions, hyphen- and slash-separated subwords are tested independently, all-uppercase alphabetic runs of two or more letters count as acronyms in any position, and surrounding punctuation and brackets are ignored. Null, empty, and cells containing no letters pass.

**Example**

```{case} string_checks.is_title_case
```

## is_not_title_case

> Complement of `is_title_case`. Returns True when values are NOT in proper title case.

**Example**

```{case} string_checks.is_not_title_case
```

## split_parts_have_equal_length

> Splits a string by a separator and checks if both parts have equal length. Generic operator for validating paired data formats where both parts must have the same level of detail or precision.
>
> Parameters:
>
> - `separator`: The delimiter to split on (default: "/")

**Engine behavior:** the lengths of all parts (two or more) are compared in Unicode characters; `separator` must be a non-empty literal string. Null or empty cells pass, a cell without the separator has no split parts to compare and passes, and empty parts count as ordinary zero-length parts.

**Example**

```{case} string_checks.split_parts_have_equal_length
```

## split_parts_have_unequal_length

> Complement of `split_parts_have_equal_length`. Returns True when parts have unequal lengths (indicates a violation).

**Example**

```{case} string_checks.split_parts_have_unequal_length
```
