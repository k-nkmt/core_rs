# Metadata operators

> Column and dataset existence checks, including validating the presence of variables and checking for inconsistencies in enumerated column patterns.

**Engine behavior:** these examples use `Record Data` column presence. A leading `--` expands against the target domain, and presence checks inspect the schema rather than cell values.

## exists

> True if the column exists in the current dataframe. (Works for datasets and variables)
>
> > --OCCUR is present in dataset
>
> ```yaml
> - name: "--OCCUR"
>   operator: "exists"
> ```
>
> > Domain SJ exists
>
> ```yaml
> Rule Type: Domain Presence Check
> Check:
>   all:
>     - name: "SJ"
>       operator: "exists"
> ```

**Example**

```{case} presence.exists.present_column
```

## not_exists

> Complement of `exists`
>
> > AEOCCUR not present in dataset
>
> ```yaml
> - name: "AEOCCUR"
>   operator: "not_exists"
> ```
>
> > Domain SJ does not exist
>
> ```yaml
> Rule Type: Domain Presence Check
> Check:
>   all:
>     - name: "SJ"
>       operator: "not_exists"
> ```

**Example**

```{case} presence.not_exists.absent_column
```
