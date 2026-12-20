# Enumerated column operators

**Engine behavior:** enumerated-column checks inspect a numbered series such as `TSVAL`, `TSVAL1`, `TSVAL2`; the initial unnumbered column is part of the series.

## inconsistent_enumerated_columns

> Checks for inconsistencies in enumerated columns of a DataFrame. Starting with the smallest/largest enumeration of the given variable, returns True if VARIABLE(N+1) is populated but VARIABLE(N) is not populated. Repeats for all variables belonging to the enumeration. Note that the initial variable will not have an index (VARIABLE) and the next enumerated variable has index 1 (VARIABLE1).
>
> ex: Check if there are inconsistencies in the TSVAL columns (TSVAL, TSVAL1, TSVAL2, etc.)
>
> ```yaml
> Check:
>   all:
>     - name: "TSVAL"
>       operator: "inconsistent_enumerated_columns"
> ```

**Example**

```{case} enumerated_columns.direct_tsval
```

## not_in_enumerated_columns

**Example**

```{case} enumerated_columns.core_002097
```
