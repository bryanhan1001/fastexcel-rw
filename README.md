# fastexcel-rw

![License](https://img.shields.io/badge/license-MIT-blue.svg)
![Python](https://img.shields.io/badge/python-3.9+-blue.svg)
![Rust](https://img.shields.io/badge/rust-1.85+-orange.svg)
![Performance](https://img.shields.io/badge/performance-3.8x%20faster-brightgreen.svg)

This is a fork of [ToucanToco/fastexcel](https://github.com/ToucanToco/fastexcel) with **Excel writing functionality** added.

## 🚀 What's New

This fork extends the original fastexcel library with:

- **Excel Writing Support**: Write data to Excel files with high performance
- **Multiple Data Types**: Support for strings, numbers, booleans, and more
- **Multi-worksheet**: Create and manage multiple worksheets
- **Pandas Integration**: Direct DataFrame writing support
- **Rust 1.85+ Support**: Updated Rust toolchain requirements

## 📈 Performance

- **3.8x faster** than Python xlsxwriter
- **9.4x faster** than openpyxl
- **Memory efficient** with Rust's zero-copy design

## 🔧 Installation

### Quick Install from GitHub

```bash
pip install git+https://github.com/bryanhan1001/fastexcel-rw.git
```

### Install from Source

```bash
# Clone the repository
git clone https://github.com/bryanhan1001/fastexcel-rw.git
cd fastexcel-rw

# Install with writer feature
maturin develop --features writer

# Or build wheel
maturin build --features writer
```

## 💻 Usage

### Writing Excel Files

```python
import fastexcel_rw

# Create writer (supports context manager)
with fastexcel_rw.create_writer("output.xlsx") as writer:
    data = [
        ["Alice", 25, "New York"],
        ["Bob", 30, "Los Angeles"],
        ["Charlie", 35, "Chicago"],
    ]
    headers = ["Name", "Age", "City"]
    writer.write_sheet_data(data, "Sheet1", headers)
```

### Writing DataFrames / Arrow

```python
import pandas as pd
import fastexcel_rw

df = pd.DataFrame({
    "Name": ["Alice", "Bob", "Charlie"],
    "Age": [25, 30, 35],
    "City": ["New York", "Los Angeles", "Chicago"],
})

# Supports pandas DataFrame, Polars DataFrame, PyArrow Table / RecordBatch
with fastexcel_rw.create_writer("dataframe.xlsx") as writer:
    writer.write_dataframe(df, "Sheet1")
```

## 🔄 Reading Excel Files

The original reading functionality remains unchanged:

```python
import fastexcel_rw

excel_file = fastexcel_rw.read_excel("data.xlsx")
sheet = excel_file.load_sheet_by_name("Sheet1")
data = sheet.to_arrow()
```

## 📝 License

This project maintains the same **MIT License** as the original:

```
MIT License

Copyright (c) 2024 ToucanToco

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## 🤝 Contributing

This is a community fork. Contributions are welcome!

1. Fork the repository
2. Create your feature branch (`git checkout -b feature/amazing-feature`)
3. Commit your changes (`git commit -m 'Add some amazing feature'`)
4. Push to the branch (`git push origin feature/amazing-feature`)
5. Open a Pull Request

## 🙏 Acknowledgments

- Original [fastexcel](https://github.com/ToucanToco/fastexcel) by ToucanToco
- [rust_xlsxwriter](https://github.com/jmcnamara/rust_xlsxwriter) for Excel writing functionality
- [calamine](https://github.com/tafia/calamine) for Excel reading functionality

## 📊 Benchmarks

| Operation | fastexcel-rw | xlsxwriter | openpyxl |
|-----------|---------------|------------|----------|
| Write 10K rows | 0.5s | 1.9s | 4.7s |
| Write 100K rows | 2.1s | 8.0s | 19.8s |
| Memory usage | 45MB | 120MB | 180MB |

---

**Note**: This is an independent fork and is not officially associated with ToucanToco or the original fastexcel project. 