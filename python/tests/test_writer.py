from __future__ import annotations

import os
import tempfile
from datetime import date, datetime, time
from decimal import Decimal
from pathlib import Path

import numpy as np
import pandas as pd
import polars as pl
import pyarrow as pa
import pytest

try:
    from fastexcel_rw import create_writer, read_excel

    WRITER_AVAILABLE = True
except ImportError:
    WRITER_AVAILABLE = False


@pytest.mark.skipif(not WRITER_AVAILABLE, reason="Writer feature not available")
class TestExcelWriter:
    """Test Excel writing functionality"""

    def test_create_writer(self):
        """Test creating writer"""
        with tempfile.NamedTemporaryFile(suffix=".xlsx", delete=False) as tmp:
            tmp_path = tmp.name

        try:
            writer = create_writer(tmp_path)
            assert writer is not None
            assert writer.is_open()
            assert writer.file_path == tmp_path
            writer.close()
            assert not writer.is_open()
        finally:
            if os.path.exists(tmp_path):
                os.unlink(tmp_path)

    def test_write_simple_data(self):
        """Test writing simple data and verify content and dtypes"""
        with tempfile.NamedTemporaryFile(suffix=".xlsx", delete=False) as tmp:
            tmp_path = tmp.name

        try:
            writer = create_writer(tmp_path)

            data = [["Alice", 25, True], ["Bob", 30, False], ["Charlie", 35, True]]
            headers = ["Name", "Age", "Active"]

            writer.write_sheet_data(data, "Sheet1", headers)
            writer.save()

            assert os.path.exists(tmp_path)
            assert os.path.getsize(tmp_path) > 0

            excel_reader = read_excel(tmp_path)
            assert excel_reader.sheet_names == ["Sheet1"]

            sheet = excel_reader.load_sheet(0)
            rb = sheet.to_arrow()
            assert pa.types.is_string(rb.schema.field("Name").type)
            assert pa.types.is_floating(rb.schema.field("Age").type)
            assert pa.types.is_boolean(rb.schema.field("Active").type)

            df = rb.to_pandas()
            assert list(df.columns) == ["Name", "Age", "Active"]
            assert df["Name"].tolist() == ["Alice", "Bob", "Charlie"]
            assert df["Age"].tolist() == [25.0, 30.0, 35.0]
            assert df["Active"].dtype == bool
            assert df["Active"].tolist() == [True, False, True]
        finally:
            if os.path.exists(tmp_path):
                os.unlink(tmp_path)

    def test_write_multiple_sheets(self):
        """Test writing multiple worksheets and verify content"""
        with tempfile.NamedTemporaryFile(suffix=".xlsx", delete=False) as tmp:
            tmp_path = tmp.name

        try:
            writer = create_writer(tmp_path)
            writer.write_sheet_data([["A", 1], ["B", 2]], "Sheet1", ["Letter", "Number"])
            writer.write_sheet_data([["X", 10], ["Y", 20]], "Sheet2", ["Letter", "Value"])
            writer.save()

            assert os.path.exists(tmp_path)

            excel_reader = read_excel(tmp_path)
            assert excel_reader.sheet_names == ["Sheet1", "Sheet2"]

            df1 = excel_reader.load_sheet(0).to_pandas()
            assert list(df1.columns) == ["Letter", "Number"]
            assert df1["Letter"].tolist() == ["A", "B"]
            assert df1["Number"].tolist() == [1.0, 2.0]

            df2 = excel_reader.load_sheet(1).to_pandas()
            assert list(df2.columns) == ["Letter", "Value"]
            assert df2["Letter"].tolist() == ["X", "Y"]
            assert df2["Value"].tolist() == [10.0, 20.0]
        finally:
            if os.path.exists(tmp_path):
                os.unlink(tmp_path)

    def test_write_different_data_types(self):
        """Test writing different data types including dates, times, NaN, and tuples"""
        with tempfile.NamedTemporaryFile(suffix=".xlsx", delete=False) as tmp:
            tmp_path = tmp.name

        try:
            writer = create_writer(tmp_path)

            data = [
                ("Text", 42, 3.14, True, None, date(2024, 5, 1), datetime(2024, 5, 1, 12, 30, 0)),
                ("Another", -10, float("nan"), False, "Not None", date(2025, 1, 2), time(9, 15, 0)),
            ]
            headers = ["String", "Integer", "Float", "Boolean", "Nullable", "Date", "DTOrTime"]

            writer.write_sheet_data(data, "Mixed Types", headers)
            writer.save()

            assert os.path.exists(tmp_path)

            excel_reader = read_excel(tmp_path)
            rb = excel_reader.load_sheet(0).to_arrow()
            assert pa.types.is_boolean(rb.schema.field("Boolean").type)
            assert pa.types.is_timestamp(rb.schema.field("Date").type)

            df = rb.to_pandas()
            assert list(df.columns) == headers
            assert df["String"].tolist() == ["Text", "Another"]
            assert df["Integer"].tolist() == [42.0, -10.0]
            assert df["Float"].iloc[0] == 3.14
            assert pd.isna(df["Float"].iloc[1])
            assert df["Boolean"].dtype == bool
            assert df["Boolean"].tolist() == [True, False]
            assert pd.isna(df["Nullable"].iloc[0])
            assert df["Nullable"].iloc[1] == "Not None"
            assert df["Date"].iloc[0] == pd.Timestamp("2024-05-01")
            assert df["Date"].iloc[1] == pd.Timestamp("2025-01-02")
        finally:
            if os.path.exists(tmp_path):
                os.unlink(tmp_path)

    def test_write_dataframe_pandas(self, tmp_path: Path):
        """Test writing pandas DataFrame with and without index, integer cols, and nulls"""
        out_path = tmp_path / "pandas.xlsx"
        df = pd.DataFrame(
            {
                "Name": ["Alice", "Bob", "Charlie"],
                "Score": [95.5, float("nan"), 88.0],
                "Active": [True, False, True],
                "Joined": pd.to_datetime(["2024-01-10", pd.NaT, "2024-03-15"]),
            }
        )
        df_named_idx = df.copy()
        df_named_idx.index = pd.Index(["r1", "r2", "r3"], name="row_id")
        df_int_cols = pd.DataFrame([[1, 2], [3, 4]])

        with create_writer(out_path) as writer:
            writer.write_dataframe(df, "NoIndex", index=False)
            writer.write_dataframe(df, "UnnamedIndex", index=True)
            writer.write_dataframe(df_named_idx, "NamedIndex", index=True)
            writer.write_dataframe(df_int_cols, "IntCols")

        reader = read_excel(out_path)
        assert reader.sheet_names == ["NoIndex", "UnnamedIndex", "NamedIndex", "IntCols"]

        rb_no_idx = reader.load_sheet_by_name("NoIndex").to_arrow()
        assert rb_no_idx.schema.names == ["Name", "Score", "Active", "Joined"]
        assert pa.types.is_boolean(rb_no_idx.schema.field("Active").type)
        assert pa.types.is_timestamp(rb_no_idx.schema.field("Joined").type)
        df_read = rb_no_idx.to_pandas()
        assert df_read["Name"].tolist() == ["Alice", "Bob", "Charlie"]
        assert pd.isna(df_read["Score"].iloc[1])
        assert df_read["Active"].tolist() == [True, False, True]
        assert pd.isna(df_read["Joined"].iloc[1])

        df_unnamed = reader.load_sheet_by_name("UnnamedIndex").to_pandas()
        assert list(df_unnamed.columns) == ["index", "Name", "Score", "Active", "Joined"]
        assert df_unnamed["index"].tolist() == [0.0, 1.0, 2.0]

        df_named = reader.load_sheet_by_name("NamedIndex").to_pandas()
        assert list(df_named.columns) == ["row_id", "Name", "Score", "Active", "Joined"]
        assert df_named["row_id"].tolist() == ["r1", "r2", "r3"]

        df_int_read = reader.load_sheet_by_name("IntCols").to_pandas()
        assert list(df_int_read.columns) == ["0", "1"]
        assert df_int_read["0"].tolist() == [1.0, 3.0]

    def test_write_dataframe_index_name_collision(self, tmp_path: Path):
        """Test index=True succeeds even when DataFrame already has an 'index' column"""
        out_path = tmp_path / "index_collision.xlsx"
        df_unnamed = pd.DataFrame({"index": ["a", "b"], "val": [1, 2]})
        df_named = pd.DataFrame({"id": [10, 20], "val": [3, 4]})
        df_named.index = pd.Index(["x", "y"], name="id")

        with create_writer(out_path) as writer:
            writer.write_dataframe(df_unnamed, "UnnamedCollision", index=True)
            writer.write_dataframe(df_named, "NamedCollision", index=True)

        reader = read_excel(out_path)
        df1 = reader.load_sheet_by_name("UnnamedCollision").to_pandas()
        assert list(df1.columns) == ["level_0", "index", "val"]
        assert df1["level_0"].tolist() == [0.0, 1.0]
        assert df1["index"].tolist() == ["a", "b"]

        df2 = reader.load_sheet_by_name("NamedCollision").to_pandas()
        assert list(df2.columns) == ["id_0", "id", "val"]
        assert df2["id_0"].tolist() == ["x", "y"]
        assert df2["id"].tolist() == [10.0, 20.0]

    def test_write_arrow_timezones_and_extended_types(self, tmp_path: Path):
        """Test timezone-aware timestamps, Decimal128, Time32, Float16, and complex List/Struct"""
        out_path = tmp_path / "arrow_extended.xlsx"
        table = pa.table(
            {
                "ts_shanghai": pa.array(
                    [datetime(2024, 1, 1, 0, 0, 0)],
                    type=pa.timestamp("ms", tz="UTC"),
                ).cast(pa.timestamp("ms", tz="Asia/Shanghai")),
                "dec": pa.array([Decimal("12.34")], type=pa.decimal128(10, 2)),
                "t32": pa.array([time(14, 30, 5)], type=pa.time32("s")),
                "f16": pa.array([np.float16(2.5)], type=pa.float16()),
                "nested": pa.array([[1, 2, 3]]),
                "struct_col": pa.array([{"k": "v"}]),
            }
        )

        with create_writer(out_path) as writer:
            writer.write_arrow(table, "Extended")

        reader = read_excel(out_path)
        rb = reader.load_sheet_by_name("Extended").to_arrow()
        df = rb.to_pandas()
        # 2024-01-01 00:00:00 UTC in Asia/Shanghai is 08:00:00 local wall-clock time
        assert df["ts_shanghai"].iloc[0] == pd.Timestamp("2024-01-01 08:00:00")
        assert abs(df["dec"].iloc[0] - 12.34) < 1e-6
        assert abs(df["f16"].iloc[0] - 2.5) < 1e-3
        assert df["nested"].iloc[0] == "[1, 2, 3]"
        assert "k" in df["struct_col"].iloc[0]

    def test_write_arrow_timezone_zoneinfo_fallback(
        self, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
    ):
        """Test ZoneInfo fallback when pyarrow.compute.local_timestamp lacks OS tzdata"""
        import pyarrow.compute as pc

        def _missing_tzdata(_arr):
            raise pa.ArrowInvalid("Timezone database not found")

        monkeypatch.setattr(pc, "local_timestamp", _missing_tzdata)

        out_path = tmp_path / "arrow_tz_fallback.xlsx"
        table = pa.table(
            {
                "ts_shanghai": pa.array(
                    [datetime(2024, 1, 1, 0, 0, 0), None, datetime(2024, 6, 1, 12, 0, 0)],
                    type=pa.timestamp("ns", tz="UTC"),
                ).cast(pa.timestamp("ns", tz="Asia/Shanghai")),
                "ts_offset": pa.array(
                    [datetime(2024, 1, 1, 0, 0, 0), None, datetime(2024, 6, 1, 12, 0, 0)],
                    type=pa.timestamp("ms", tz="UTC"),
                ).cast(pa.timestamp("ms", tz="+08:00")),
            }
        )

        with create_writer(out_path) as writer:
            writer.write_arrow(table, "Fallback")

        df = read_excel(out_path).load_sheet_by_name("Fallback").to_pandas()
        assert df["ts_shanghai"].iloc[0] == pd.Timestamp("2024-01-01 08:00:00")
        assert pd.isna(df["ts_shanghai"].iloc[1])
        assert df["ts_shanghai"].iloc[2] == pd.Timestamp("2024-06-01 20:00:00")
        assert df["ts_offset"].iloc[0] == pd.Timestamp("2024-01-01 08:00:00")
        assert pd.isna(df["ts_offset"].iloc[1])
        assert df["ts_offset"].iloc[2] == pd.Timestamp("2024-06-01 20:00:00")

    def test_write_sheet_data_numpy_scalars_decimal_and_atomicity(self, tmp_path: Path):
        """Test NumPy scalars, Decimal, and atomic pre-validation on invalid rows"""
        out_path = tmp_path / "numpy_decimal.xlsx"
        writer = create_writer(out_path)

        # Invalid row mid-way must NOT corrupt writer state or add a partial sheet
        with pytest.raises(TypeError, match="Each row must be a sequence"):
            writer.write_sheet_data([[1, 2], "not_a_row"], "AtomicSheet", ["A", "B"])
        assert writer.sheet_names == []

        rows = [
            [
                np.int64(7),
                np.float32(1.5),
                np.bool_(True),
                Decimal("99.95"),
                Decimal("NaN"),
            ],
            [
                np.int32(-3),
                np.float64(float("nan")),
                np.bool_(False),
                Decimal("0.25"),
                np.str_("hi"),
            ],
        ]
        writer.write_sheet_data(rows, "AtomicSheet", ["I", "F", "B", "D", "Opt"])
        writer.save()

        reader = read_excel(out_path)
        assert reader.sheet_names == ["AtomicSheet"]
        rb = reader.load_sheet_by_name("AtomicSheet").to_arrow()
        assert pa.types.is_boolean(rb.schema.field("B").type)
        df = rb.to_pandas()
        assert df["I"].tolist() == [7.0, -3.0]
        assert df["F"].iloc[0] == 1.5
        assert pd.isna(df["F"].iloc[1])
        assert df["B"].tolist() == [True, False]
        assert df["D"].tolist() == [99.95, 0.25]
        assert pd.isna(df["Opt"].iloc[0])
        assert df["Opt"].iloc[1] == "hi"

    def test_constant_memory_mode(self, tmp_path: Path):
        """Test constant_memory=True streaming mode with both sheet_data and Arrow/DataFrame"""
        out_path = tmp_path / "constant_mem.xlsx"
        df = pd.DataFrame({"x": list(range(100)), "flag": [i % 2 == 0 for i in range(100)]})

        with create_writer(out_path, constant_memory=True) as writer:
            writer.write_sheet_data([["a", 1, True], ["b", 2, False]], "Rows", ["S", "N", "B"])
            writer.write_dataframe(df, "StreamDF")

        reader = read_excel(out_path)
        assert reader.sheet_names == ["Rows", "StreamDF"]
        rb_rows = reader.load_sheet_by_name("Rows").to_arrow()
        assert pa.types.is_boolean(rb_rows.schema.field("B").type)
        assert rb_rows["S"].to_pylist() == ["a", "b"]

        rb_df = reader.load_sheet_by_name("StreamDF").to_arrow()
        assert rb_df.num_rows == 100
        assert pa.types.is_boolean(rb_df.schema.field("flag").type)
        assert rb_df["x"].to_pylist()[99] == 99.0

    def test_write_dataframe_polars_and_arrow(self, tmp_path: Path):
        """Test writing Polars DataFrame, PyArrow Table, and PyArrow RecordBatch"""
        out_path = tmp_path / "columnar.xlsx"
        pl_df = pl.DataFrame({"a": [1, 2, 3], "b": ["x", "y", None], "c": [True, False, True]})
        pa_table = pa.table({"k": [10, 20], "v": [1.5, float("nan")]})
        pa_batch = pa.record_batch({"m": ["p", "q"], "flag": [False, True]})

        with create_writer(out_path) as writer:
            writer.write_dataframe(pl_df, "Polars")
            writer.write_dataframe(pa_table, "ArrowTable")
            writer.write_dataframe(pa_batch, "ArrowBatch")
            writer.write_arrow(pa_table, "DirectArrow")
            writer.write_arrow(pa_batch, "NoHeaders", include_headers=False)

        reader = read_excel(out_path)
        assert reader.sheet_names == [
            "Polars",
            "ArrowTable",
            "ArrowBatch",
            "DirectArrow",
            "NoHeaders",
        ]

        pl_read = reader.load_sheet_by_name("Polars").to_polars()
        assert pl_read.columns == ["a", "b", "c"]
        assert pl_read["c"].dtype == pl.Boolean
        assert pl_read["b"].to_list() == ["x", "y", None]

        tbl_read = reader.load_sheet_by_name("DirectArrow").to_pandas()
        assert list(tbl_read.columns) == ["k", "v"]
        assert pd.isna(tbl_read["v"].iloc[1])

        no_hdr = reader.load_sheet_by_name("NoHeaders", header_row=None).to_pandas()
        assert no_hdr.shape == (2, 2)
        assert no_hdr.iloc[0, 0] == "p"
        assert no_hdr.iloc[1, 1] is True or bool(no_hdr.iloc[1, 1]) is True

    def test_save_to_buffer_and_roundtrip(self):
        """Test save_to_buffer returns valid xlsx bytes readable by read_excel"""
        writer = create_writer("unused.xlsx")
        writer.write_sheet_data([["Alice", True, 10]], "BufSheet", ["Name", "Flag", "Count"])
        xlsx_bytes = writer.save_to_buffer()
        assert not writer.is_open()
        assert isinstance(xlsx_bytes, bytes)
        assert len(xlsx_bytes) > 0

        reader = read_excel(xlsx_bytes)
        assert reader.sheet_names == ["BufSheet"]
        rb = reader.load_sheet(0).to_arrow()
        assert pa.types.is_boolean(rb.schema.field("Flag").type)
        assert rb["Name"].to_pylist() == ["Alice"]

    def test_save_failure_preserves_open_state(self, tmp_path: Path):
        """Test failed save() leaves workbook open for retry via save_to_buffer()"""
        bad_path = tmp_path / "does_not_exist" / "file.xlsx"
        writer = create_writer(bad_path)
        writer.write_sheet_data([["ok"]], "S1", ["Col"])
        with pytest.raises(RuntimeError, match="Failed to save workbook"):
            writer.save()
        assert writer.is_open()
        buf = writer.save_to_buffer()
        assert len(buf) > 0
        assert not writer.is_open()

    def test_context_manager_save_and_exception(self, tmp_path: Path):
        """Test context manager saves on normal exit and discards on exception"""
        ok_path = tmp_path / "ctx_ok.xlsx"
        with create_writer(ok_path) as writer:
            writer.write_sheet_data([[1, 2]], "S1", ["A", "B"])
            assert writer.is_open()
        assert not writer.is_open()
        assert ok_path.exists()
        assert read_excel(ok_path).sheet_names == ["S1"]

        err_path = tmp_path / "ctx_err.xlsx"
        with pytest.raises(RuntimeError, match="boom"):
            with create_writer(err_path) as writer:
                writer.write_sheet_data([[1, 2]], "S1", ["A", "B"])
                raise RuntimeError("boom")
        assert not writer.is_open()
        assert not err_path.exists()

    def test_path_object(self):
        """Test using Path object"""
        with tempfile.NamedTemporaryFile(suffix=".xlsx", delete=False) as tmp:
            tmp_path = Path(tmp.name)

        try:
            writer = create_writer(tmp_path)
            writer.write_sheet_data([["Test", "Data"]], "PathTest", ["Col1", "Col2"])
            writer.save()

            assert tmp_path.exists()
            df = read_excel(tmp_path).load_sheet(0).to_pandas()
            assert list(df.columns) == ["Col1", "Col2"]
            assert df["Col1"].tolist() == ["Test"]
            assert df["Col2"].tolist() == ["Data"]
        finally:
            if tmp_path.exists():
                tmp_path.unlink()

    def test_sheet_names_property(self):
        """Test sheet_names getter"""
        with tempfile.NamedTemporaryFile(suffix=".xlsx", delete=False) as tmp:
            tmp_path = tmp.name

        try:
            writer = create_writer(tmp_path)
            assert writer.sheet_names == []

            writer.write_sheet_data([["A", 1]], "FirstSheet", ["Col1", "Col2"])
            assert writer.sheet_names == ["FirstSheet"]

            writer.write_sheet_data([["B", 2]], "SecondSheet", ["Col1", "Col2"])
            assert writer.sheet_names == ["FirstSheet", "SecondSheet"]

            writer.close()
        finally:
            if os.path.exists(tmp_path):
                os.unlink(tmp_path)

    def test_empty_data_error(self):
        """Test that empty data raises error"""
        with tempfile.NamedTemporaryFile(suffix=".xlsx", delete=False) as tmp:
            tmp_path = tmp.name

        try:
            writer = create_writer(tmp_path)
            with pytest.raises(ValueError, match="Data cannot be empty"):
                writer.write_sheet_data([], "Sheet1", ["Col1"])
            writer.close()
        finally:
            if os.path.exists(tmp_path):
                os.unlink(tmp_path)

    def test_empty_sheet_name_error(self):
        """Test that empty sheet name raises error"""
        with tempfile.NamedTemporaryFile(suffix=".xlsx", delete=False) as tmp:
            tmp_path = tmp.name

        try:
            writer = create_writer(tmp_path)
            with pytest.raises(ValueError, match="Sheet name cannot be empty"):
                writer.write_sheet_data([["A", 1]], "", ["Col1"])
            writer.close()
        finally:
            if os.path.exists(tmp_path):
                os.unlink(tmp_path)

    def test_invalid_sheet_names(self, tmp_path: Path):
        """Test Excel sheet name length and forbidden character validation"""
        writer = create_writer(tmp_path / "invalid.xlsx")
        with pytest.raises(ValueError, match="exceeds Excel limit of 31"):
            writer.write_sheet_data([["A"]], "x" * 32)
        with pytest.raises(ValueError, match="invalid character"):
            writer.write_sheet_data([["A"]], "bad/name")
        assert writer.sheet_names == []

    def test_duplicate_sheet_name_error_case_insensitive(self):
        """Test that duplicate sheet names (case-insensitive) raise error"""
        with tempfile.NamedTemporaryFile(suffix=".xlsx", delete=False) as tmp:
            tmp_path = tmp.name

        try:
            writer = create_writer(tmp_path)
            writer.write_sheet_data([["A", 1]], "Sheet1", ["Col1"])
            with pytest.raises(ValueError, match="Sheet 'Sheet1' already exists"):
                writer.write_sheet_data([["B", 2]], "Sheet1", ["Col1"])
            with pytest.raises(ValueError, match="Sheet 'sheet1' already exists"):
                writer.write_sheet_data([["B", 2]], "sheet1", ["Col1"])
            writer.close()
        finally:
            if os.path.exists(tmp_path):
                os.unlink(tmp_path)

    def test_empty_headers_error_does_not_corrupt_state(self):
        """Test empty headers error leaves writer state clean for subsequent writes"""
        with tempfile.NamedTemporaryFile(suffix=".xlsx", delete=False) as tmp:
            tmp_path = tmp.name

        try:
            writer = create_writer(tmp_path)
            with pytest.raises(ValueError, match="Headers list cannot be empty if provided"):
                writer.write_sheet_data([["A", 1]], "Sheet1", [])
            assert writer.sheet_names == []
            # Subsequent valid write to same sheet name must succeed
            writer.write_sheet_data([["A", 1]], "Sheet1", ["Col1", "Col2"])
            assert writer.sheet_names == ["Sheet1"]
            writer.close()
        finally:
            if os.path.exists(tmp_path):
                os.unlink(tmp_path)


@pytest.mark.skipif(WRITER_AVAILABLE, reason="Writer feature is available")
def test_writer_not_available():
    """Test error handling when writer feature is not available"""
    with pytest.raises(ImportError, match="Writing functionality is not available"):
        create_writer("test.xlsx")
