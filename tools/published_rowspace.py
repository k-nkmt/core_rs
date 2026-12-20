"""Row-aligned columnar spaces: values, static types, definite absence, provenance.

The comparator's independent evaluation composes ordinary tables, joined
row pairs, and supplemental qualifier pivots through one representation.
A row space carries what the engine's type-driven semantics need and raw
value lists cannot supply:

- the static Arrow type class of every column, so an all-null numeric
  column is still distinguishable from an all-null text column;
- the set of names that are definitely absent — referenced by the rule
  and statically known not to exist, distinct both from present columns
  and from unknown names — so emptiness questions about them have
  definite answers;
- per-column or per-row provenance, so annotated evidence can be checked
  against the physical rows a value came from.

Everything evaluation needs to know about a row travels through this
type rather than through side channels.
"""

import pyarrow as pa

TEXT = "text"    # Utf8 / LargeUtf8
INT = "int64"    # Int64
FLOAT = "float64"  # Float64
LIST = "list"    # virtual set/list operation results
OTHER = "other"  # anything else; type-driven leaves abstain


def type_class(data_type):
    """The engine-relevant type class of an Arrow data type."""
    if pa.types.is_string(data_type) or pa.types.is_large_string(data_type):
        return TEXT
    if pa.types.is_int64(data_type):
        return INT
    if pa.types.is_float64(data_type):
        return FLOAT
    return OTHER


def infer_type(values):
    """The type class of a virtual column from its non-null values.

    Operation results do not carry a static schema in this independent
    evaluation, so their type class is inferred from the values they
    bind.  An all-null or mixed column is OTHER; leaves whose semantics
    are type-driven abstain on it rather than guess.
    """
    classes = set()
    for value in values:
        if value is None:
            continue
        if isinstance(value, bool):
            return OTHER
        if isinstance(value, list):
            classes.add(LIST)
        elif isinstance(value, str):
            classes.add(TEXT)
        elif type(value) is int:
            classes.add(INT)
        elif type(value) is float:
            classes.add(FLOAT)
        else:
            return OTHER
    if not classes:
        return OTHER
    if classes == {INT}:
        return INT
    if classes in ({FLOAT}, {INT, FLOAT}):
        return FLOAT
    if len(classes) == 1:
        return classes.pop()
    return OTHER


class Column:
    """One logical column: per-row values, a static type class, provenance.

    `provenance` is either None or a per-row list of source descriptors
    whose meaning the constructing driver owns — linked supplemental row
    indexes for qualifier projections, source row indexes for joined
    columns.  Evaluation itself never reads it; evidence verification
    does.
    """

    __slots__ = ("values", "type", "provenance")

    def __init__(self, values, type, provenance=None):
        self.values = values
        self.type = type
        self.provenance = provenance


class RowSpace:
    """A row-aligned set of named columns plus static absence knowledge.

    `absent` holds names the rule references that are statically known
    not to exist in this space — supplemental qualifiers no row declares.
    They are not columns, but emptiness questions about them have
    definite answers, unlike merely unknown names.  `row_origins`, when
    present, is a per-row descriptor list the constructing driver owns
    (joined row pairs); evaluation never reads it.
    """

    __slots__ = ("columns", "num_rows", "absent", "row_origins")

    def __init__(self, columns, num_rows, absent=frozenset(), row_origins=None):
        if num_rows < 0 or any(not isinstance(column, Column) or len(column.values) != num_rows
                               for column in columns.values()):
            raise ValueError("row space columns must align to num_rows")
        if len(set(columns)) != len(columns) or absent & columns.keys():
            raise ValueError("row space names must be unique and absent names must not be columns")
        if row_origins is not None and len(row_origins) != num_rows:
            raise ValueError("row origins must align to num_rows")
        self.columns = dict(columns)
        self.num_rows = num_rows
        self.absent = frozenset(absent)
        self.row_origins = row_origins

    @classmethod
    def from_table(cls, table):
        """Lift a physical Arrow table, preserving static column types."""
        columns = {}
        for index, name in enumerate(table.column_names):
            field = table.schema.field(index)
            columns[name] = Column(table[name].to_pylist(), type_class(field.type))
        return cls(columns, table.num_rows)

    def with_columns(self, added):
        """A copy of this space with additional or replaced columns."""
        columns = dict(self.columns)
        columns.update(added)
        return RowSpace(columns, self.num_rows, absent=self.absent - added.keys(),
                        row_origins=self.row_origins)
