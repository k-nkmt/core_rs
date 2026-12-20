# Date operators

> Date and time specific operations for comparing dates, validating date completeness, checking date formats, and validating ISO-8601 durations.

**Engine behavior:** comparisons use text date columns and `date_component` (`auto` by default) to select the comparison precision. Validity, duration, and interval checks follow the SQL behavior of the reference implementation and may differ from its Python parsers. Non-string input columns are `incomplete`; absent columns yield `skip`.

## date_equal_to

> Date comparison. Compare `name` to `value`. Compares partial dates if `date_component` is specified.
>
> The `date_component` parameter accepts: `"year"`, `"month"`, `"day"`, `"hour"`, `"minute"`, `"second"`, `"microsecond"`, or `"auto"`.
>
> When `date_component: "auto"` is used, the operator automatically detects the precision of both dates and compares at the common (less precise) level.
>
> ```yaml
> - name: "AESTDTC"
>   operator: "date_equal_to"
>   value: "RFSTDTC"
>   date_component: "auto"
> ```

**Example**

```{case} date.date_equal_to
```

## date_not_equal_to

> Complement of `date_equal_to`
>
> Date comparison. Compare `name` to `value`. Compares partial dates if `date_component` is specified. Supports `date_component: "auto"`.

**Example**

```{case} date.date_not_equal_to
```

## date_greater_than

> Date comparison. Compare `name` to `value`. Compares partial dates if `date_component` is specified. Supports `date_component: "auto"`.
>
> > Year part of BRTHDTC > 2021
>
> ```yaml
> - name: "BRTHDTC"
>   operator: "date_greater_than"
>   date_component: "year"
>   value: "2021"
> ```

**Example**

```{case} date.date_greater_than
```

## date_greater_than_or_equal_to

> Date comparison. Compare `name` to `value`. Compares partial dates if `date_component` is specified. Supports `date_component: "auto"`.
>
> > Year part of BRTHDTC >= 2021
>
> ```yaml
> - name: "BRTHDTC"
>   operator: "date_greater_than_or_equal_to"
>   date_component: "year"
>   value: "2021"
> ```

**Example**

```{case} date.date_greater_than_or_equal_to
```

## date_less_than

> Date comparison. Compare `name` to `value`. Compares partial dates if `date_component` is specified. Supports `date_component: "auto"`.
>
> > AEENDTC < AESTDTC
>
> ```yaml
> - name: "AEENDTC"
>   operator: "date_less_than"
>   value: "AESTDTC"
> ```
>
> > SSDTC < all DS.DSSTDTC when SSSTRESC = "DEAD"
>
> ```yaml
> Check:
>   all:
>     - name: "SSSTRESC"
>       operator: "equal_to"
>       value: "DEAD"
>     - name: "SSDTC"
>       operator: "date_less_than"
>       value: "$max_ds_dsstdtc"
> Operations:
>   - operator: "max_date"
>     domain: "DS"
>     name: "DSSTDTC"
>     id: "$max_ds_dsstdtc"
> ```

**Example**

```{case} date.date_less_than
```

## date_less_than_or_equal_to

> Date comparison. Compare `name` to `value`. Compares partial dates if `date_component` is specified. Supports `date_component: "auto"`.
>
> > AEENDTC <= AESTDTC
>
> ```yaml
> - name: "AEENDTC"
>   operator: "date_less_than_or_equal_to"
>   value: "AESTDTC"
> ```

**Example**

```{case} date.date_less_than_or_equal_to
```

## is_complete_date

> Date check
>
> > DM.RFSTDTC = complete date
>
> ```yaml
> - name: "RFSTDTC"
>   operator: "is_complete_date"
> ```

**Example**

```{case} date.is_complete_date
```

## is_incomplete_date

> Complement of `is_complete_date`
>
> Date check
>
> > DM.RFSTDTC ^= complete date
>
> ```yaml
> - name: "RFSTDTC"
>   operator: "is_incomplete_date"
> ```

**Example**

```{case} date.is_incomplete_date
```

## invalid_date

> The operator performs date validation against complete and partial dates with uncertainty in the following order:
>
> 1. Attempts to parse using [dateutil.parser.isoparse()](https://dateutil.readthedocs.io/en/stable/parser.html)
> 2. If parsing fails and the string contains uncertainty indicators (`/`, `--`, `-:`), validates against an extended ISO 8601 dates regex pattern
> 3. If parsing succeeds, dates are still validated against the regex pattern.
>
> ```yaml
> - name: "BRTHDTC"
>   operator: "invalid_date"
> ```

**Example**

```{case} date.invalid_date
```

## invalid_duration

> Duration ISO-8601 check, returns True if a duration is not in ISO-8601 format. The negative parameter must be specified to indicate if negative durations are either allowed (True) or disallowed (False)
>
> > DURVAR is invalid (negative durations disallowed)
>
> ```yaml
> - name: "DURVAR"
>   operator: "invalid_duration"
>   negative: False
> ```

**Example**

```{case} date.invalid_duration
```

## invalid_date_interval

**Engine behavior:** accepts a date/date, date/duration, or duration/date interval endpoint pair.

**Example**

```{case} date.invalid_date_interval
```
