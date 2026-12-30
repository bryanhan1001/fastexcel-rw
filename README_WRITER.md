# fastexcel-rw Writer Feature

fastexcel-rw supports high-performance Excel file writing via `rust_xlsxwriter`!

## Installation

The `writer` feature is enabled by default when installing from source or building wheels:

```bash
maturin develop
```

To build without writer support:

```bash
maturin build --no-default-features --features pyo3/extension-module
```

## Features

- **High Performance Writing**: Built on `rust_xlsxwriter` with zero-copy PyArrow columnar export and GIL release
- **Multiple Data Types**: Strings, numbers, booleans, `datetime.date`, `datetime.datetime`, `datetime.time`, and nulls
- **Multiple Worksheets**: Create and manage multiple worksheets with Excel validation rules
- **DataFrame & Arrow Integration**: Direct writing from pandas DataFrames, Polars DataFrames, PyArrow Tables, and PyArrow RecordBatches
- **In-Memory Output**: `save_to_buffer()` returns `.xlsx` bytes directly
- **Context Manager**: Supports `with create_writer(path) as writer:`

## Basic Usage

### Create Simple Excel File

```python
from fastexcel_rw import create_writer

with create_writer("output.xlsx") as writer:
    data = [
        ["Alice", 25, True],
        ["Bob", 30, False],
        ["Charlie", 35, True],
    ]
    headers = ["Name", "Age", "Active"]
    writer.write_sheet_data(data, "Sheet1", headers)
```

### Write Multiple Worksheets

```python
from fastexcel_rw import create_writer

with create_writer("multi_sheet.xlsx") as writer:
    employee_data = [
        ["Alice", "Engineer", 8500],
        ["Bob", "Designer", 7500],
    ]
    writer.write_sheet_data(employee_data, "Employees", ["Name", "Position", "Salary"])

    sales_data = [
        ["2024-01", 1200, 25.99],
        ["2024-02", 1500, 26.50],
    ]
    writer.write_sheet_data(sales_data, "Sales", ["Month", "Volume", "Price"])
```

### Write from pandas, Polars, or PyArrow

```python
import pandas as pd
import pyarrow as pa
from fastexcel_rw import create_writer

df = pd.DataFrame(
    {
        "Product": ["A", "B", "C"],
        "Price": [10.5, 20.0, 15.75],
        "In_Stock": [True, False, True],
    }
)

with create_writer("from_dataframe.xlsx") as writer:
    writer.write_dataframe(df, "Products")
    writer.write_dataframe(df, "WithIndex", index=True)
    writer.write_arrow(pa.Table.from_pandas(df), "FromArrow")
```

### Save to Bytes Buffer

```python
from fastexcel_rw import create_writer, read_excel

writer = create_writer("unused.xlsx")
writer.write_sheet_data([["Alice", 25]], "Sheet1", ["Name", "Age"])
xlsx_bytes = writer.save_to_buffer()

reader = read_excel(xlsx_bytes)
```

## API Reference

### `create_writer(file_path, *, constant_memory=False)`

Create a new Excel writer.

**Parameters:**
- `file_path`: Output file path (`str` or `Path`, expands `~`)
- `constant_memory`: Enable streaming constant-memory mode for very large worksheets (default `False`)

**Returns:** `ExcelWriter` instance

### `ExcelWriter` Class

#### `write_sheet_data(data, sheet_name, headers=None)`

Write 2D sequence data (lists or tuples) to the specified worksheet.

#### `write_arrow(data, sheet_name, *, include_headers=True)`

Write a `pyarrow.RecordBatch` or `pyarrow.Table` directly without Python row boxing (releases the GIL).

#### `write_dataframe(df, sheet_name, index=None)`

Write data from a pandas DataFrame, Polars DataFrame, PyArrow Table, or PyArrow RecordBatch.
When `index=True` for pandas, the index is placed as the first column.

#### `save()`

Save the Excel file to disk (releases the GIL). On failure, the workbook remains open for retry.

#### `save_to_buffer()`

Save the workbook to an in-memory `bytes` buffer (releases the GIL).

#### `close()`

Close the writer (equivalent to `save()`).

#### Context Manager (`__enter__` / `__exit__`)

Saves automatically on normal exit; discards the workbook without writing on exception.

## Supported Data Types (`write_sheet_data`)

| Python Type | Excel Type | Description |
|-------------|-----------|-------------|
| `None` | Empty | Empty cell |
| `bool` | Boolean | `True` / `False` |
| `str` | Text | String data |
| `int` | Number | Integer |
| `float` | Number / Empty | Float (`NaN` skipped as empty) |
| `datetime.datetime` | Datetime | Formatted as `yyyy-mm-dd hh:mm:ss` |
| `datetime.date` | Date | Formatted as `yyyy-mm-dd` |
| `datetime.time` | Time | Formatted as `hh:mm:ss` |
| Others | Text | Converted via `str()` |

## Combining with Reading Functionality

```python
from fastexcel_rw import create_writer, read_excel

reader = read_excel("input.xlsx")
df = reader.load_sheet_by_name("Data").to_pandas()
df["New_Column"] = df["Value"] * 2

with create_writer("processed.xlsx") as writer:
    writer.write_dataframe(df, "Processed_Data")
```

## Complete Example

See `examples/writer_example.py` for complete usage examples.
