use std::collections::HashSet;
use std::sync::Arc;

use arrow::array::{
    Array, BooleanArray, Date32Array, Date64Array, Decimal128Array, Float16Array, Float32Array,
    Float64Array, Int16Array, Int32Array, Int64Array, Int8Array, LargeStringArray, StringArray,
    StringViewArray, Time32MillisecondArray, Time32SecondArray, Time64MicrosecondArray,
    Time64NanosecondArray, TimestampMicrosecondArray, TimestampMillisecondArray,
    TimestampNanosecondArray, TimestampSecondArray, UInt16Array, UInt32Array, UInt64Array,
    UInt8Array,
};
use arrow::compute::cast;
use arrow::datatypes::{DataType as ArrowDataType, TimeUnit};
use arrow::pyarrow::FromPyArrow;
use arrow::record_batch::RecordBatch;
use arrow::util::display::{ArrayFormatter, FormatOptions};
use chrono::{DateTime, Datelike, NaiveDate, TimeDelta, Timelike};
use pyo3::exceptions::{PyRuntimeError, PyTypeError, PyValueError};
use pyo3::intern;
use pyo3::prelude::*;
use pyo3::types::{
    PyBool, PyByteArray, PyBytes, PyDict, PyFloat, PyInt, PyList, PySequence, PyString, PyType,
};
use rust_xlsxwriter::{ExcelDateTime, Format, Workbook, Worksheet};

const MAX_EXCEL_ROWS: u32 = 1_048_576;
const MAX_EXCEL_COLS: u16 = 16_384;
const MAX_SHEET_NAME_LEN: usize = 31;
const FORBIDDEN_SHEET_NAME_CHARS: [char; 7] = ['[', ']', ':', '*', '?', '/', '\\'];

struct ExcelFormats {
    date: Format,
    datetime: Format,
    time: Format,
    epoch: NaiveDate,
}

impl ExcelFormats {
    fn new() -> Self {
        Self {
            date: Format::new().set_num_format("yyyy-mm-dd"),
            datetime: Format::new().set_num_format("yyyy-mm-dd hh:mm:ss"),
            time: Format::new().set_num_format("hh:mm:ss"),
            epoch: NaiveDate::from_ymd_opt(1970, 1, 1).expect("valid epoch"),
        }
    }
}

/// Lazily imported Python classes for `abi3` compatibility (`datetime` and `decimal`).
struct PyExtraTypes<'py> {
    datetime_cls: Bound<'py, PyType>,
    date_cls: Bound<'py, PyType>,
    time_cls: Bound<'py, PyType>,
    decimal_cls: Bound<'py, PyType>,
}

impl<'py> PyExtraTypes<'py> {
    fn import(py: Python<'py>) -> PyResult<Self> {
        let mod_dt = py.import(intern!(py, "datetime"))?;
        let mod_dec = py.import(intern!(py, "decimal"))?;
        Ok(Self {
            datetime_cls: mod_dt.getattr(intern!(py, "datetime"))?.downcast_into()?,
            date_cls: mod_dt.getattr(intern!(py, "date"))?.downcast_into()?,
            time_cls: mod_dt.getattr(intern!(py, "time"))?.downcast_into()?,
            decimal_cls: mod_dec.getattr(intern!(py, "Decimal"))?.downcast_into()?,
        })
    }
}

fn is_non_row_sequence(obj: &Bound<'_, PyAny>) -> bool {
    obj.is_instance_of::<PyString>()
        || obj.is_instance_of::<PyBytes>()
        || obj.is_instance_of::<PyByteArray>()
}

fn check_col_index(col_num: usize) -> PyResult<u16> {
    let col = u16::try_from(col_num).map_err(|_| {
        PyValueError::new_err(format!(
            "Column index {col_num} exceeds Excel limit of {MAX_EXCEL_COLS} columns"
        ))
    })?;
    if col >= MAX_EXCEL_COLS {
        return Err(PyValueError::new_err(format!(
            "Column index {col_num} exceeds Excel limit of {MAX_EXCEL_COLS} columns"
        )));
    }
    Ok(col)
}

fn check_row_index(row_num: usize) -> PyResult<u32> {
    let row = u32::try_from(row_num).map_err(|_| {
        PyValueError::new_err(format!(
            "Row index {row_num} exceeds Excel limit of {MAX_EXCEL_ROWS} rows"
        ))
    })?;
    if row >= MAX_EXCEL_ROWS {
        return Err(PyValueError::new_err(format!(
            "Row index {row_num} exceeds Excel limit of {MAX_EXCEL_ROWS} rows"
        )));
    }
    Ok(row)
}

fn xlsx_err(context: &str, err: rust_xlsxwriter::XlsxError) -> String {
    format!("{context}: {err}")
}

/// Parses fixed timezone offset strings like "+08:00", "-05:30", "+0800", "UTC", "Z" into seconds.
fn parse_fixed_offset_secs(tz: &str) -> Option<i64> {
    if tz.eq_ignore_ascii_case("UTC") || tz == "Z" {
        return Some(0);
    }
    let bytes = tz.as_bytes();
    let sign: i64 = match *bytes.first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let rest = &tz[1..];
    let (h_str, m_str) = if let Some((h, m)) = rest.split_once(':') {
        (h, m)
    } else if rest.len() == 4 {
        (&rest[..2], &rest[2..])
    } else if rest.len() == 2 {
        (rest, "00")
    } else {
        return None;
    };
    let hours: i64 = h_str.parse().ok()?;
    let mins: i64 = m_str.parse().ok()?;
    if !(0..=23).contains(&hours) || !(0..=59).contains(&mins) {
        return None;
    }
    Some(sign * (hours * 3600 + mins * 60))
}

#[allow(clippy::too_many_arguments)]
fn write_ymd_hms_milli(
    worksheet: &mut Worksheet,
    row: u32,
    col: u16,
    year: i32,
    month: u8,
    day: u8,
    hour: u16,
    min: u8,
    sec: u8,
    milli: u16,
    fmt: &Format,
    include_time: bool,
) -> Result<(), String> {
    let excel_dt = u16::try_from(year)
        .ok()
        .filter(|&y| (1900..=9999).contains(&y))
        .and_then(|y| ExcelDateTime::from_ymd(y, month, day).ok())
        .and_then(|dt| {
            if include_time {
                dt.and_hms_milli(hour, min, sec, milli).ok()
            } else {
                Some(dt)
            }
        });

    if let Some(dt) = excel_dt {
        worksheet
            .write_datetime_with_format(row, col, &dt, fmt)
            .map_err(|e| xlsx_err("Failed to write datetime", e))?;
    } else {
        let fallback = if include_time {
            if milli > 0 {
                format!("{year:04}-{month:02}-{day:02} {hour:02}:{min:02}:{sec:02}.{milli:03}")
            } else {
                format!("{year:04}-{month:02}-{day:02} {hour:02}:{min:02}:{sec:02}")
            }
        } else {
            format!("{year:04}-{month:02}-{day:02}")
        };
        worksheet
            .write_string(row, col, &fallback)
            .map_err(|e| xlsx_err("Failed to write date string fallback", e))?;
    }
    Ok(())
}

fn write_naive_datetime(
    worksheet: &mut Worksheet,
    row: u32,
    col: u16,
    dt: chrono::NaiveDateTime,
    fmt: &Format,
) -> Result<(), String> {
    let ns = dt.nanosecond();
    let (sec, milli) = if ns >= 1_000_000_000 {
        (dt.second().min(59) as u8, 999u16)
    } else {
        (dt.second() as u8, (ns / 1_000_000) as u16)
    };
    write_ymd_hms_milli(
        worksheet,
        row,
        col,
        dt.year(),
        dt.month() as u8,
        dt.day() as u8,
        dt.hour() as u16,
        dt.minute() as u8,
        sec,
        milli,
        fmt,
        true,
    )
}

fn write_time_millis(
    worksheet: &mut Worksheet,
    row: u32,
    col: u16,
    total_ms: i64,
    fmt: &Format,
) -> Result<(), String> {
    if total_ms >= 0 {
        let total_secs = total_ms / 1_000;
        let milli = (total_ms % 1_000) as u16;
        let sec = (total_secs % 60) as u8;
        let total_mins = total_secs / 60;
        let min = (total_mins % 60) as u8;
        let hours = total_mins / 60;
        if let Ok(hour_u16) = u16::try_from(hours) {
            if let Ok(excel_time) = ExcelDateTime::from_hms_milli(hour_u16, min, sec, milli) {
                worksheet
                    .write_datetime_with_format(row, col, &excel_time, fmt)
                    .map_err(|e| xlsx_err("Failed to write time", e))?;
                return Ok(());
            }
        }
    }
    worksheet
        .write_string(row, col, total_ms.to_string())
        .map_err(|e| xlsx_err("Failed to write time fallback", e))?;
    Ok(())
}

/// Typed column handle prepared once per RecordBatch so cells can be written in strict
/// row-major order (required for `constant_memory` and optimal for `rust_xlsxwriter`).
enum ArrowCol<'a> {
    Null,
    Bool(&'a BooleanArray),
    Int8(&'a Int8Array),
    Int16(&'a Int16Array),
    Int32(&'a Int32Array),
    Int64(&'a Int64Array),
    UInt8(&'a UInt8Array),
    UInt16(&'a UInt16Array),
    UInt32(&'a UInt32Array),
    UInt64(&'a UInt64Array),
    Float16(&'a Float16Array),
    Float32(&'a Float32Array),
    Float64(&'a Float64Array),
    Utf8(&'a StringArray),
    LargeUtf8(&'a LargeStringArray),
    Utf8View(&'a StringViewArray),
    Date32(&'a Date32Array),
    Date64(&'a Date64Array),
    Time32Sec(&'a Time32SecondArray),
    Time32Ms(&'a Time32MillisecondArray),
    Time64Us(&'a Time64MicrosecondArray),
    Time64Ns(&'a Time64NanosecondArray),
    TsSec(&'a TimestampSecondArray, i64),
    TsMs(&'a TimestampMillisecondArray, i64),
    TsUs(&'a TimestampMicrosecondArray, i64),
    TsNs(&'a TimestampNanosecondArray, i64),
    Decimal128(&'a Decimal128Array),
    CastedUtf8(Arc<dyn Array>),
    Formatted(ArrayFormatter<'a>),
}

impl<'a> ArrowCol<'a> {
    fn from_array(col_array: &'a Arc<dyn Array>, col_idx: u16) -> Result<Self, String> {
        let any = col_array.as_any();
        Ok(match col_array.data_type() {
            ArrowDataType::Null => Self::Null,
            ArrowDataType::Boolean => Self::Bool(any.downcast_ref().expect("Boolean")),
            ArrowDataType::Int8 => Self::Int8(any.downcast_ref().expect("Int8")),
            ArrowDataType::Int16 => Self::Int16(any.downcast_ref().expect("Int16")),
            ArrowDataType::Int32 => Self::Int32(any.downcast_ref().expect("Int32")),
            ArrowDataType::Int64 => Self::Int64(any.downcast_ref().expect("Int64")),
            ArrowDataType::UInt8 => Self::UInt8(any.downcast_ref().expect("UInt8")),
            ArrowDataType::UInt16 => Self::UInt16(any.downcast_ref().expect("UInt16")),
            ArrowDataType::UInt32 => Self::UInt32(any.downcast_ref().expect("UInt32")),
            ArrowDataType::UInt64 => Self::UInt64(any.downcast_ref().expect("UInt64")),
            ArrowDataType::Float16 => Self::Float16(any.downcast_ref().expect("Float16")),
            ArrowDataType::Float32 => Self::Float32(any.downcast_ref().expect("Float32")),
            ArrowDataType::Float64 => Self::Float64(any.downcast_ref().expect("Float64")),
            ArrowDataType::Utf8 => Self::Utf8(any.downcast_ref().expect("Utf8")),
            ArrowDataType::LargeUtf8 => Self::LargeUtf8(any.downcast_ref().expect("LargeUtf8")),
            ArrowDataType::Utf8View => Self::Utf8View(any.downcast_ref().expect("Utf8View")),
            ArrowDataType::Date32 => Self::Date32(any.downcast_ref().expect("Date32")),
            ArrowDataType::Date64 => Self::Date64(any.downcast_ref().expect("Date64")),
            ArrowDataType::Time32(TimeUnit::Second) => {
                Self::Time32Sec(any.downcast_ref().expect("Time32Sec"))
            }
            ArrowDataType::Time32(TimeUnit::Millisecond) => {
                Self::Time32Ms(any.downcast_ref().expect("Time32Ms"))
            }
            ArrowDataType::Time64(TimeUnit::Microsecond) => {
                Self::Time64Us(any.downcast_ref().expect("Time64Us"))
            }
            ArrowDataType::Time64(TimeUnit::Nanosecond) => {
                Self::Time64Ns(any.downcast_ref().expect("Time64Ns"))
            }
            ArrowDataType::Timestamp(unit, tz) => {
                let offset_secs = tz.as_deref().and_then(parse_fixed_offset_secs).unwrap_or(0);
                match unit {
                    TimeUnit::Second => {
                        Self::TsSec(any.downcast_ref().expect("TsSec"), offset_secs)
                    }
                    TimeUnit::Millisecond => {
                        Self::TsMs(any.downcast_ref().expect("TsMs"), offset_secs)
                    }
                    TimeUnit::Microsecond => {
                        Self::TsUs(any.downcast_ref().expect("TsUs"), offset_secs)
                    }
                    TimeUnit::Nanosecond => {
                        Self::TsNs(any.downcast_ref().expect("TsNs"), offset_secs)
                    }
                }
            }
            ArrowDataType::Decimal128(_, _) => {
                Self::Decimal128(any.downcast_ref().expect("Decimal128"))
            }
            _ => {
                if let Ok(casted) = cast(col_array, &ArrowDataType::Utf8) {
                    Self::CastedUtf8(casted)
                } else {
                    let fmt =
                        ArrayFormatter::try_new(col_array.as_ref(), &FormatOptions::default())
                            .map_err(|e| {
                                format!("Unsupported Arrow type for column {col_idx}: {e}")
                            })?;
                    Self::Formatted(fmt)
                }
            }
        })
    }

    #[inline]
    fn write_cell(
        &self,
        worksheet: &mut Worksheet,
        row: u32,
        col: u16,
        idx: usize,
        formats: &ExcelFormats,
        raw_array: &Arc<dyn Array>,
    ) -> Result<(), String> {
        if matches!(self, Self::Null) || raw_array.is_null(idx) {
            return Ok(());
        }
        match self {
            Self::Null => {}
            Self::Bool(arr) => {
                worksheet
                    .write_boolean(row, col, arr.value(idx))
                    .map_err(|e| xlsx_err("Failed to write boolean", e))?;
            }
            Self::Int8(arr) => {
                worksheet
                    .write_number(row, col, f64::from(arr.value(idx)))
                    .map_err(|e| xlsx_err("Failed to write number", e))?;
            }
            Self::Int16(arr) => {
                worksheet
                    .write_number(row, col, f64::from(arr.value(idx)))
                    .map_err(|e| xlsx_err("Failed to write number", e))?;
            }
            Self::Int32(arr) => {
                worksheet
                    .write_number(row, col, f64::from(arr.value(idx)))
                    .map_err(|e| xlsx_err("Failed to write number", e))?;
            }
            Self::Int64(arr) => {
                worksheet
                    .write_number(row, col, arr.value(idx) as f64)
                    .map_err(|e| xlsx_err("Failed to write number", e))?;
            }
            Self::UInt8(arr) => {
                worksheet
                    .write_number(row, col, f64::from(arr.value(idx)))
                    .map_err(|e| xlsx_err("Failed to write number", e))?;
            }
            Self::UInt16(arr) => {
                worksheet
                    .write_number(row, col, f64::from(arr.value(idx)))
                    .map_err(|e| xlsx_err("Failed to write number", e))?;
            }
            Self::UInt32(arr) => {
                worksheet
                    .write_number(row, col, f64::from(arr.value(idx)))
                    .map_err(|e| xlsx_err("Failed to write number", e))?;
            }
            Self::UInt64(arr) => {
                worksheet
                    .write_number(row, col, arr.value(idx) as f64)
                    .map_err(|e| xlsx_err("Failed to write number", e))?;
            }
            Self::Float16(arr) => {
                let v = arr.value(idx).to_f64();
                if !v.is_nan() {
                    worksheet
                        .write_number(row, col, v)
                        .map_err(|e| xlsx_err("Failed to write number", e))?;
                }
            }
            Self::Float32(arr) => {
                let v = f64::from(arr.value(idx));
                if !v.is_nan() {
                    worksheet
                        .write_number(row, col, v)
                        .map_err(|e| xlsx_err("Failed to write number", e))?;
                }
            }
            Self::Float64(arr) => {
                let v = arr.value(idx);
                if !v.is_nan() {
                    worksheet
                        .write_number(row, col, v)
                        .map_err(|e| xlsx_err("Failed to write number", e))?;
                }
            }
            Self::Utf8(arr) => {
                worksheet
                    .write_string(row, col, arr.value(idx))
                    .map_err(|e| xlsx_err("Failed to write string", e))?;
            }
            Self::LargeUtf8(arr) => {
                worksheet
                    .write_string(row, col, arr.value(idx))
                    .map_err(|e| xlsx_err("Failed to write string", e))?;
            }
            Self::Utf8View(arr) => {
                worksheet
                    .write_string(row, col, arr.value(idx))
                    .map_err(|e| xlsx_err("Failed to write string", e))?;
            }
            Self::Date32(arr) => {
                let days = arr.value(idx);
                if let Some(date) = formats
                    .epoch
                    .checked_add_signed(TimeDelta::days(i64::from(days)))
                {
                    write_ymd_hms_milli(
                        worksheet,
                        row,
                        col,
                        date.year(),
                        date.month() as u8,
                        date.day() as u8,
                        0,
                        0,
                        0,
                        0,
                        &formats.date,
                        false,
                    )?;
                } else {
                    worksheet
                        .write_string(row, col, days.to_string())
                        .map_err(|e| xlsx_err("Failed to write date fallback", e))?;
                }
            }
            Self::Date64(arr) => {
                let ms = arr.value(idx);
                if let Some(dt) = DateTime::from_timestamp_millis(ms) {
                    write_naive_datetime(worksheet, row, col, dt.naive_utc(), &formats.date)?;
                } else {
                    worksheet
                        .write_string(row, col, ms.to_string())
                        .map_err(|e| xlsx_err("Failed to write date fallback", e))?;
                }
            }
            Self::Time32Sec(arr) => {
                write_time_millis(
                    worksheet,
                    row,
                    col,
                    i64::from(arr.value(idx)) * 1_000,
                    &formats.time,
                )?;
            }
            Self::Time32Ms(arr) => {
                write_time_millis(
                    worksheet,
                    row,
                    col,
                    i64::from(arr.value(idx)),
                    &formats.time,
                )?;
            }
            Self::Time64Us(arr) => {
                write_time_millis(worksheet, row, col, arr.value(idx) / 1_000, &formats.time)?;
            }
            Self::Time64Ns(arr) => {
                write_time_millis(
                    worksheet,
                    row,
                    col,
                    arr.value(idx) / 1_000_000,
                    &formats.time,
                )?;
            }
            Self::TsSec(arr, offset_secs) => {
                let v = arr.value(idx);
                if let Some(dt) = DateTime::from_timestamp(v, 0) {
                    let naive = dt.naive_utc() + TimeDelta::seconds(*offset_secs);
                    write_naive_datetime(worksheet, row, col, naive, &formats.datetime)?;
                } else {
                    worksheet
                        .write_string(row, col, v.to_string())
                        .map_err(|e| xlsx_err("Failed to write timestamp fallback", e))?;
                }
            }
            Self::TsMs(arr, offset_secs) => {
                let v = arr.value(idx);
                if let Some(dt) = DateTime::from_timestamp_millis(v) {
                    let naive = dt.naive_utc() + TimeDelta::seconds(*offset_secs);
                    write_naive_datetime(worksheet, row, col, naive, &formats.datetime)?;
                } else {
                    worksheet
                        .write_string(row, col, v.to_string())
                        .map_err(|e| xlsx_err("Failed to write timestamp fallback", e))?;
                }
            }
            Self::TsUs(arr, offset_secs) => {
                let v = arr.value(idx);
                if let Some(dt) = DateTime::from_timestamp_micros(v) {
                    let naive = dt.naive_utc() + TimeDelta::seconds(*offset_secs);
                    write_naive_datetime(worksheet, row, col, naive, &formats.datetime)?;
                } else {
                    worksheet
                        .write_string(row, col, v.to_string())
                        .map_err(|e| xlsx_err("Failed to write timestamp fallback", e))?;
                }
            }
            Self::TsNs(arr, offset_secs) => {
                let dt = DateTime::from_timestamp_nanos(arr.value(idx));
                let naive = dt.naive_utc() + TimeDelta::seconds(*offset_secs);
                write_naive_datetime(worksheet, row, col, naive, &formats.datetime)?;
            }
            Self::Decimal128(arr) => {
                let s = arr.value_as_string(idx);
                if let Ok(v) = s.parse::<f64>() {
                    if v.is_finite() {
                        worksheet
                            .write_number(row, col, v)
                            .map_err(|e| xlsx_err("Failed to write decimal", e))?;
                        return Ok(());
                    }
                }
                worksheet
                    .write_string(row, col, &s)
                    .map_err(|e| xlsx_err("Failed to write decimal string", e))?;
            }
            Self::CastedUtf8(arr) => {
                let str_arr = arr
                    .as_any()
                    .downcast_ref::<StringArray>()
                    .expect("casted to Utf8");
                if !str_arr.is_null(idx) {
                    worksheet
                        .write_string(row, col, str_arr.value(idx))
                        .map_err(|e| xlsx_err("Failed to write string", e))?;
                }
            }
            Self::Formatted(fmt) => {
                let text = fmt.value(idx).to_string();
                worksheet
                    .write_string(row, col, &text)
                    .map_err(|e| xlsx_err("Failed to write formatted value", e))?;
            }
        }
        Ok(())
    }
}

/// Localizes a single timezone-aware PyArrow Array or ChunkedArray into naive local
/// timestamps. Tries C++ `pyarrow.compute.local_timestamp` first, and falls back to
/// Python's `zoneinfo.ZoneInfo` (which uses the `tzdata` package on Windows when Arrow
/// C++ cannot locate the OS timezone database, e.g. Windows + PyArrow <= 21).
fn localize_timestamp_column<'py>(
    py: Python<'py>,
    pa: &Bound<'py, PyAny>,
    local_ts: &Bound<'py, PyAny>,
    col: &Bound<'py, PyAny>,
    tz_str: &str,
    unit: &str,
) -> PyResult<Bound<'py, PyAny>> {
    if let Ok(localized) = local_ts.call1((col,)) {
        return Ok(localized);
    }

    // Fixed offsets ("+08:00", "UTC", "Z") are handled directly in Rust without Python iteration.
    if parse_fixed_offset_secs(tz_str).is_some() {
        return Ok(col.clone());
    }

    // Fallback for IANA timezones via stdlib zoneinfo (supported on Python 3.9+ with tzdata).
    let Ok(zoneinfo_mod) = py.import(intern!(py, "zoneinfo")) else {
        return Ok(col.clone());
    };
    let Ok(zi) = zoneinfo_mod
        .getattr(intern!(py, "ZoneInfo"))?
        .call1((tz_str,))
    else {
        return Ok(col.clone());
    };

    let utc_kwargs = PyDict::new(py);
    utc_kwargs.set_item("tz", "UTC")?;
    let utc_type = pa
        .getattr(intern!(py, "timestamp"))?
        .call((unit,), Some(&utc_kwargs))?;
    let utc_col = col.call_method1(intern!(py, "cast"), (utc_type,))?;
    let utc_vals = utc_col.call_method0(intern!(py, "to_pylist"))?;

    let replace_kwargs = PyDict::new(py);
    replace_kwargs.set_item("tzinfo", py.None())?;
    let local_list = PyList::empty(py);
    for item in utc_vals.try_iter()? {
        let item = item?;
        if item.is_none() {
            local_list.append(py.None())?;
        } else {
            let localized_dt = item
                .call_method1(intern!(py, "astimezone"), (&zi,))?
                .call_method(intern!(py, "replace"), (), Some(&replace_kwargs))?;
            local_list.append(localized_dt)?;
        }
    }

    let target_unit = if unit == "ns" { "us" } else { unit };
    let naive_type = pa
        .getattr(intern!(py, "timestamp"))?
        .call1((target_unit,))?;
    let arr_kwargs = PyDict::new(py);
    arr_kwargs.set_item("type", naive_type)?;
    pa.getattr(intern!(py, "array"))?
        .call((local_list,), Some(&arr_kwargs))
}

/// Converts any timezone-aware timestamp columns in a PyArrow Table or RecordBatch into
/// naive local wall-clock timestamps using `pyarrow.compute.local_timestamp` (with a
/// `zoneinfo` fallback for Windows environments without an Arrow C++ tzdata directory).
fn localize_pyarrow_timestamps<'py>(
    py: Python<'py>,
    data: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let schema = data.getattr(intern!(py, "schema"))?;
    let pa = py.import(intern!(py, "pyarrow"))?;
    let pa_types = pa.getattr(intern!(py, "types"))?;
    let is_timestamp = pa_types.getattr(intern!(py, "is_timestamp"))?;

    let mut tz_cols: Vec<(usize, String, String, String)> = Vec::new();
    for (idx, field_res) in schema.try_iter()?.enumerate() {
        let field = field_res?;
        let ftype = field.getattr(intern!(py, "type"))?;
        if is_timestamp.call1((&ftype,))?.is_truthy()? {
            let tz = ftype.getattr(intern!(py, "tz"))?;
            if !tz.is_none() {
                let name: String = field.getattr(intern!(py, "name"))?.extract()?;
                let tz_str: String = tz.extract()?;
                let unit: String = ftype.getattr(intern!(py, "unit"))?.extract()?;
                tz_cols.push((idx, name, tz_str, unit));
            }
        }
    }

    if tz_cols.is_empty() {
        return Ok(data.clone());
    }

    let pc = py.import(intern!(py, "pyarrow.compute"))?;
    let local_ts = pc.getattr(intern!(py, "local_timestamp"))?;

    if data.hasattr(intern!(py, "set_column"))? {
        // pyarrow.Table
        let mut table = data.clone();
        for (idx, name, tz_str, unit) in tz_cols {
            let col = table.call_method1(intern!(py, "column"), (idx,))?;
            let localized = localize_timestamp_column(py, &pa, &local_ts, &col, &tz_str, &unit)?;
            table = table.call_method1(intern!(py, "set_column"), (idx, name, localized))?;
        }
        Ok(table)
    } else {
        // pyarrow.RecordBatch
        let tz_map: std::collections::HashMap<usize, (String, String)> = tz_cols
            .into_iter()
            .map(|(idx, _, tz_str, unit)| (idx, (tz_str, unit)))
            .collect();
        let num_cols: usize = data.getattr(intern!(py, "num_columns"))?.extract()?;
        let new_cols = PyList::empty(py);
        let names = PyList::empty(py);
        for idx in 0..num_cols {
            let col = data.call_method1(intern!(py, "column"), (idx,))?;
            let field = schema.call_method1(intern!(py, "field"), (idx,))?;
            names.append(field.getattr(intern!(py, "name"))?)?;
            if let Some((tz_str, unit)) = tz_map.get(&idx) {
                let localized = localize_timestamp_column(py, &pa, &local_ts, &col, tz_str, unit)?;
                new_cols.append(localized)?;
            } else {
                new_cols.append(col)?;
            }
        }
        let kwargs = PyDict::new(py);
        kwargs.set_item("names", names)?;
        pa.getattr(intern!(py, "RecordBatch"))?.call_method(
            "from_arrays",
            (new_cols,),
            Some(&kwargs),
        )
    }
}

/// Resets a pandas DataFrame index safely even when the index name collides with an existing
/// column (e.g., an unnamed index when the DataFrame already contains a column named `"index"`).
fn reset_pandas_index<'py>(py: Python<'py>, df: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    match df.call_method0(intern!(py, "reset_index")) {
        Ok(reset_df) => Ok(reset_df),
        Err(err) if err.is_instance_of::<PyValueError>(py) => {
            let mut existing: HashSet<String> = HashSet::new();
            for col in df.getattr(intern!(py, "columns"))?.try_iter()? {
                existing.insert(col?.str()?.to_cow()?.into_owned());
            }

            let copy_kwargs = PyDict::new(py);
            copy_kwargs.set_item("deep", false)?;
            let shallow = df.call_method("copy", (), Some(&copy_kwargs))?;
            let idx_obj = shallow.getattr(intern!(py, "index"))?;
            let nlevels: usize = idx_obj
                .getattr(intern!(py, "nlevels"))
                .and_then(|v| v.extract())
                .unwrap_or(1);

            if nlevels > 1 {
                let raw_names: Vec<Option<String>> = idx_obj
                    .getattr(intern!(py, "names"))?
                    .try_iter()?
                    .map(|item| {
                        let item = item?;
                        if item.is_none() {
                            Ok(None)
                        } else {
                            Ok(Some(item.str()?.to_cow()?.into_owned()))
                        }
                    })
                    .collect::<PyResult<_>>()?;
                let mut new_names: Vec<String> = Vec::with_capacity(raw_names.len());
                for (level_i, opt_name) in raw_names.into_iter().enumerate() {
                    let base = opt_name
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| format!("level_{level_i}"));
                    let mut candidate = base.clone();
                    let mut suffix = 0usize;
                    while existing.contains(&candidate) {
                        candidate = format!("{base}_{suffix}");
                        suffix += 1;
                    }
                    existing.insert(candidate.clone());
                    new_names.push(candidate);
                }
                let renamed = idx_obj.call_method1(intern!(py, "set_names"), (new_names,))?;
                shallow.setattr(intern!(py, "index"), renamed)?;
            } else {
                let raw_name = idx_obj.getattr(intern!(py, "name"))?;
                let base = if raw_name.is_none() {
                    "level".to_string()
                } else {
                    let s = raw_name.str()?.to_cow()?.into_owned();
                    if s.is_empty() {
                        "level".to_string()
                    } else {
                        s
                    }
                };
                let mut suffix = 0usize;
                let candidate = loop {
                    let name = format!("{base}_{suffix}");
                    if !existing.contains(&name) {
                        break name;
                    }
                    suffix += 1;
                };
                let renamed = idx_obj.call_method1(intern!(py, "rename"), (candidate,))?;
                shallow.setattr(intern!(py, "index"), renamed)?;
            }

            shallow.call_method0(intern!(py, "reset_index"))
        }
        Err(err) => Err(err),
    }
}

#[allow(clippy::too_many_arguments)]
fn write_py_cell<'py>(
    py: Python<'py>,
    worksheet: &mut Worksheet,
    row: u32,
    col: u16,
    py_cell: &Bound<'py, PyAny>,
    formats: &ExcelFormats,
    extra_types: &mut Option<PyExtraTypes<'py>>,
    allow_item_unwrap: bool,
) -> PyResult<()> {
    if py_cell.is_none() {
        return Ok(());
    }

    // Fast path: None -> bool (subclass of int!) -> str -> int -> float
    if let Ok(b) = py_cell.downcast::<PyBool>() {
        worksheet
            .write_boolean(row, col, b.is_true())
            .map_err(|e| PyRuntimeError::new_err(xlsx_err("Failed to write boolean", e)))?;
        return Ok(());
    }
    if let Ok(s) = py_cell.downcast::<PyString>() {
        let text = s.to_cow()?;
        worksheet
            .write_string(row, col, text.as_ref())
            .map_err(|e| PyRuntimeError::new_err(xlsx_err("Failed to write string", e)))?;
        return Ok(());
    }
    if let Ok(i) = py_cell.downcast::<PyInt>() {
        let val = if let Ok(v) = i.extract::<i64>() {
            v as f64
        } else {
            i.extract::<f64>()?
        };
        worksheet
            .write_number(row, col, val)
            .map_err(|e| PyRuntimeError::new_err(xlsx_err("Failed to write number", e)))?;
        return Ok(());
    }
    if let Ok(f) = py_cell.downcast::<PyFloat>() {
        let v = f.value();
        if !v.is_nan() {
            worksheet
                .write_number(row, col, v)
                .map_err(|e| PyRuntimeError::new_err(xlsx_err("Failed to write number", e)))?;
        }
        return Ok(());
    }

    // Slow path: NumPy 0-D scalars (np.int64, np.bool_, np.float32, np.datetime64, ...),
    // Decimal, datetime/date/time, and string fallback.
    if allow_item_unwrap
        && py_cell
            .getattr(intern!(py, "ndim"))
            .and_then(|v| v.extract::<usize>())
            .ok()
            == Some(0)
    {
        if let Ok(item_fn) = py_cell.getattr(intern!(py, "item")) {
            if item_fn.is_callable() {
                if let Ok(native) = item_fn.call0() {
                    return write_py_cell(
                        py,
                        worksheet,
                        row,
                        col,
                        &native,
                        formats,
                        extra_types,
                        false,
                    );
                }
            }
        }
    }

    let types = match extra_types {
        Some(t) => t,
        None => extra_types.insert(PyExtraTypes::import(py)?),
    };

    if py_cell.is_instance(&types.decimal_cls)? {
        if py_cell.call_method0(intern!(py, "is_nan"))?.is_truthy()? {
            return Ok(());
        }
        if let Ok(v) = py_cell.extract::<f64>() {
            if v.is_finite() {
                worksheet
                    .write_number(row, col, v)
                    .map_err(|e| PyRuntimeError::new_err(xlsx_err("Failed to write decimal", e)))?;
                return Ok(());
            }
        }
        let s = py_cell.str()?;
        let text = s.to_cow()?;
        worksheet
            .write_string(row, col, text.as_ref())
            .map_err(|e| PyRuntimeError::new_err(xlsx_err("Failed to write decimal string", e)))?;
        return Ok(());
    }

    if py_cell.is_instance(&types.datetime_cls)? {
        let year: i32 = py_cell.getattr(intern!(py, "year"))?.extract()?;
        let month: u8 = py_cell.getattr(intern!(py, "month"))?.extract()?;
        let day: u8 = py_cell.getattr(intern!(py, "day"))?.extract()?;
        let hour: u16 = py_cell.getattr(intern!(py, "hour"))?.extract()?;
        let min: u8 = py_cell.getattr(intern!(py, "minute"))?.extract()?;
        let sec: u8 = py_cell.getattr(intern!(py, "second"))?.extract()?;
        let micro: u32 = py_cell.getattr(intern!(py, "microsecond"))?.extract()?;
        let milli = (micro / 1000) as u16;
        write_ymd_hms_milli(
            worksheet,
            row,
            col,
            year,
            month,
            day,
            hour,
            min,
            sec,
            milli,
            &formats.datetime,
            true,
        )
        .map_err(PyRuntimeError::new_err)?;
    } else if py_cell.is_instance(&types.date_cls)? {
        let year: i32 = py_cell.getattr(intern!(py, "year"))?.extract()?;
        let month: u8 = py_cell.getattr(intern!(py, "month"))?.extract()?;
        let day: u8 = py_cell.getattr(intern!(py, "day"))?.extract()?;
        write_ymd_hms_milli(
            worksheet,
            row,
            col,
            year,
            month,
            day,
            0,
            0,
            0,
            0,
            &formats.date,
            false,
        )
        .map_err(PyRuntimeError::new_err)?;
    } else if py_cell.is_instance(&types.time_cls)? {
        let hour: u16 = py_cell.getattr(intern!(py, "hour"))?.extract()?;
        let min: u8 = py_cell.getattr(intern!(py, "minute"))?.extract()?;
        let sec: u8 = py_cell.getattr(intern!(py, "second"))?.extract()?;
        let micro: u32 = py_cell.getattr(intern!(py, "microsecond"))?.extract()?;
        let milli = (micro / 1000) as u16;
        let excel_time = ExcelDateTime::from_hms_milli(hour, min, sec, milli)
            .map_err(|e| PyRuntimeError::new_err(xlsx_err("Invalid time value", e)))?;
        worksheet
            .write_datetime_with_format(row, col, &excel_time, &formats.time)
            .map_err(|e| PyRuntimeError::new_err(xlsx_err("Failed to write time", e)))?;
    } else {
        let s = py_cell.str()?;
        let text = s.to_cow()?;
        worksheet
            .write_string(row, col, text.as_ref())
            .map_err(|e| PyRuntimeError::new_err(xlsx_err("Failed to write string", e)))?;
    }
    Ok(())
}

/// Excel writer that supports writing multiple worksheets
#[pyclass(name = "ExcelWriter")]
pub struct ExcelWriter {
    workbook: Option<Workbook>,
    file_path: String,
    sheet_names: Vec<String>,
    constant_memory: bool,
}

impl ExcelWriter {
    /// Create a new Excel writer
    pub fn new(file_path: String) -> Self {
        Self::with_options(file_path, false)
    }

    /// Create a new Excel writer with explicit memory mode
    pub fn with_options(file_path: String, constant_memory: bool) -> Self {
        Self {
            workbook: Some(Workbook::new()),
            file_path,
            sheet_names: Vec::new(),
            constant_memory,
        }
    }

    fn add_named_worksheet<'a>(
        workbook: &'a mut Workbook,
        sheet_name: &str,
        constant_memory: bool,
    ) -> Result<&'a mut Worksheet, String> {
        let worksheet = if constant_memory {
            workbook.add_worksheet_with_constant_memory()
        } else {
            workbook.add_worksheet()
        };
        worksheet
            .set_name(sheet_name)
            .map_err(|e| xlsx_err("Failed to create worksheet", e))
    }

    fn validate_new_sheet(&self, sheet_name: &str) -> PyResult<()> {
        if self.workbook.is_none() {
            return Err(PyRuntimeError::new_err("Workbook has been closed"));
        }

        if sheet_name.is_empty() {
            return Err(PyValueError::new_err("Sheet name cannot be empty"));
        }

        if sheet_name.chars().count() > MAX_SHEET_NAME_LEN {
            return Err(PyValueError::new_err(format!(
                "Sheet name '{sheet_name}' exceeds Excel limit of {MAX_SHEET_NAME_LEN} characters"
            )));
        }

        if let Some(bad) = sheet_name
            .chars()
            .find(|c| FORBIDDEN_SHEET_NAME_CHARS.contains(c))
        {
            return Err(PyValueError::new_err(format!(
                "Sheet name '{sheet_name}' contains invalid character '{bad}'"
            )));
        }

        if self
            .sheet_names
            .iter()
            .any(|name| name.eq_ignore_ascii_case(sheet_name))
        {
            return Err(PyValueError::new_err(format!(
                "Sheet '{sheet_name}' already exists"
            )));
        }

        Ok(())
    }

    fn write_batches_impl(
        &mut self,
        batches: &[RecordBatch],
        sheet_name: &str,
        include_headers: bool,
    ) -> Result<(), String> {
        // Prepare typed column handles for every batch BEFORE mutating workbook so any
        // unsupported column error never leaves an empty/partial worksheet behind.
        let mut prepared_batches: Vec<Vec<ArrowCol<'_>>> = Vec::with_capacity(batches.len());
        for batch in batches {
            let mut cols = Vec::with_capacity(batch.num_columns());
            for (col_idx, col_array) in batch.columns().iter().enumerate() {
                cols.push(ArrowCol::from_array(col_array, col_idx as u16)?);
            }
            prepared_batches.push(cols);
        }

        let formats = ExcelFormats::new();
        let constant_memory = self.constant_memory;
        let workbook = self
            .workbook
            .as_mut()
            .ok_or_else(|| "Workbook has been closed".to_string())?;

        let worksheet = Self::add_named_worksheet(workbook, sheet_name, constant_memory)?;
        self.sheet_names.push(sheet_name.to_string());

        let mut row_offset: u32 = 0;
        if include_headers {
            let schema = batches[0].schema();
            for (col_idx, field) in schema.fields().iter().enumerate() {
                worksheet
                    .write_string(0, col_idx as u16, field.name())
                    .map_err(|e| xlsx_err("Failed to write header", e))?;
            }
            row_offset = 1;
        }

        // Write strictly row-major across columns for optimal rust_xlsxwriter performance
        for (batch, cols) in batches.iter().zip(prepared_batches.iter()) {
            let raw_cols = batch.columns();
            for i in 0..batch.num_rows() {
                let row = row_offset + i as u32;
                for (col_idx, (col_handle, raw_array)) in
                    cols.iter().zip(raw_cols.iter()).enumerate()
                {
                    col_handle.write_cell(
                        worksheet,
                        row,
                        col_idx as u16,
                        i,
                        &formats,
                        raw_array,
                    )?;
                }
            }
            row_offset += batch.num_rows() as u32;
        }

        Ok(())
    }

    fn write_batches(
        &mut self,
        py: Python<'_>,
        batches: Vec<RecordBatch>,
        sheet_name: &str,
        include_headers: bool,
    ) -> PyResult<()> {
        let total_rows: usize = batches.iter().map(RecordBatch::num_rows).sum();
        if total_rows == 0 {
            return Err(PyValueError::new_err("Data cannot be empty"));
        }

        let num_cols = batches[0].num_columns();
        if num_cols > MAX_EXCEL_COLS as usize {
            return Err(PyValueError::new_err(format!(
                "Column count {num_cols} exceeds Excel limit of {MAX_EXCEL_COLS} columns"
            )));
        }

        let header_rows = usize::from(include_headers);
        let total_excel_rows = total_rows.checked_add(header_rows).ok_or_else(|| {
            PyValueError::new_err(format!("Row count exceeds Excel limit of {MAX_EXCEL_ROWS}"))
        })?;
        if total_excel_rows > MAX_EXCEL_ROWS as usize {
            return Err(PyValueError::new_err(format!(
                "Row count {total_excel_rows} exceeds Excel limit of {MAX_EXCEL_ROWS} rows"
            )));
        }

        self.validate_new_sheet(sheet_name)?;

        py.allow_threads(|| self.write_batches_impl(&batches, sheet_name, include_headers))
            .map_err(PyRuntimeError::new_err)
    }
}

#[pymethods]
impl ExcelWriter {
    /// Create a new Excel writer
    #[new]
    #[pyo3(signature = (file_path, *, constant_memory = false))]
    pub fn py_new(file_path: String, constant_memory: bool) -> Self {
        Self::with_options(file_path, constant_memory)
    }

    /// Write 2D sequence data to specified worksheet
    #[pyo3(signature = (data, sheet_name, headers = None))]
    pub fn write_sheet_data(
        &mut self,
        py: Python<'_>,
        data: &Bound<'_, PyAny>,
        sheet_name: &str,
        headers: Option<Vec<String>>,
    ) -> PyResult<()> {
        if is_non_row_sequence(data) {
            return Err(PyTypeError::new_err("Data must be a sequence of rows"));
        }
        let rows = data
            .downcast::<PySequence>()
            .map_err(|_| PyTypeError::new_err("Data must be a sequence of rows"))?;

        let row_count = rows.len()?;
        if row_count == 0 {
            return Err(PyValueError::new_err("Data cannot be empty"));
        }

        if let Some(ref hdrs) = headers {
            if hdrs.is_empty() {
                return Err(PyValueError::new_err(
                    "Headers list cannot be empty if provided",
                ));
            }
            if hdrs.len() > MAX_EXCEL_COLS as usize {
                return Err(PyValueError::new_err(format!(
                    "Header count {} exceeds Excel limit of {MAX_EXCEL_COLS} columns",
                    hdrs.len()
                )));
            }
        }

        let header_rows = usize::from(headers.is_some());
        let last_row = row_count.checked_add(header_rows).ok_or_else(|| {
            PyValueError::new_err(format!("Row count exceeds Excel limit of {MAX_EXCEL_ROWS}"))
        })?;
        if last_row > MAX_EXCEL_ROWS as usize {
            return Err(PyValueError::new_err(format!(
                "Row count {last_row} exceeds Excel limit of {MAX_EXCEL_ROWS} rows"
            )));
        }

        self.validate_new_sheet(sheet_name)?;

        // Pre-validate every row sequence & column count BEFORE mutating workbook so an
        // invalid row never leaves a partial worksheet behind.
        let mut validated_rows: Vec<Bound<'_, PySequence>> = Vec::with_capacity(row_count);
        for py_row_res in rows.try_iter()? {
            let py_row = py_row_res?;
            if is_non_row_sequence(&py_row) {
                return Err(PyTypeError::new_err("Each row must be a sequence"));
            }
            let row_seq = py_row
                .downcast_into::<PySequence>()
                .map_err(|_| PyTypeError::new_err("Each row must be a sequence"))?;
            let row_len = row_seq.len()?;
            if row_len > MAX_EXCEL_COLS as usize {
                return Err(PyValueError::new_err(format!(
                    "Row column count {row_len} exceeds Excel limit of {MAX_EXCEL_COLS} columns"
                )));
            }
            validated_rows.push(row_seq);
        }
        if validated_rows.len() + header_rows > MAX_EXCEL_ROWS as usize {
            return Err(PyValueError::new_err(format!(
                "Row count {} exceeds Excel limit of {MAX_EXCEL_ROWS} rows",
                validated_rows.len() + header_rows
            )));
        }

        let formats = ExcelFormats::new();
        let mut extra_types: Option<PyExtraTypes<'_>> = None;
        let constant_memory = self.constant_memory;
        let workbook = self
            .workbook
            .as_mut()
            .ok_or_else(|| PyRuntimeError::new_err("Workbook has been closed"))?;

        let worksheet = Self::add_named_worksheet(workbook, sheet_name, constant_memory)
            .map_err(PyRuntimeError::new_err)?;

        self.sheet_names.push(sheet_name.to_string());

        let mut row_num: u32 = 0;

        if let Some(headers) = headers {
            for (col_num, header) in headers.iter().enumerate() {
                let col = check_col_index(col_num)?;
                worksheet
                    .write_string(row_num, col, header)
                    .map_err(|e| PyRuntimeError::new_err(xlsx_err("Failed to write header", e)))?;
            }
            row_num += 1;
        }

        for row_seq in validated_rows {
            let current_row = check_row_index(row_num as usize)?;

            for (col_num, py_cell_res) in row_seq.try_iter()?.enumerate() {
                let py_cell = py_cell_res?;
                if py_cell.is_none() {
                    continue;
                }
                let col = check_col_index(col_num)?;
                write_py_cell(
                    py,
                    worksheet,
                    current_row,
                    col,
                    &py_cell,
                    &formats,
                    &mut extra_types,
                    true,
                )?;
            }
            row_num += 1;
        }

        Ok(())
    }

    /// Write a PyArrow RecordBatch or Table to the specified worksheet without Python row boxing
    #[pyo3(signature = (data, sheet_name, *, include_headers = true))]
    pub fn write_arrow(
        &mut self,
        py: Python<'_>,
        data: &Bound<'_, PyAny>,
        sheet_name: &str,
        include_headers: bool,
    ) -> PyResult<()> {
        let is_record_batch = data.hasattr(intern!(py, "schema"))?
            && !data.hasattr(intern!(py, "to_batches"))?
            && data.hasattr(intern!(py, "num_columns"))?;
        let is_table =
            data.hasattr(intern!(py, "to_batches"))? && data.hasattr(intern!(py, "schema"))?;

        if !is_record_batch && !is_table {
            return Err(PyTypeError::new_err(
                "Expected a pyarrow.RecordBatch or pyarrow.Table",
            ));
        }

        let localized = localize_pyarrow_timestamps(py, data)?;

        let batches = if is_table {
            let py_batches = localized.call_method0(intern!(py, "to_batches"))?;
            let mut extracted = Vec::new();
            for item in py_batches.try_iter()? {
                let item = item?;
                extracted.push(RecordBatch::from_pyarrow_bound(&item)?);
            }
            extracted
        } else {
            vec![RecordBatch::from_pyarrow_bound(&localized)?]
        };

        self.write_batches(py, batches, sheet_name, include_headers)
    }

    /// Write data from a pandas DataFrame, Polars DataFrame, PyArrow Table, or RecordBatch
    #[pyo3(signature = (df, sheet_name, index = None))]
    pub fn write_dataframe(
        &mut self,
        py: Python<'_>,
        df: &Bound<'_, PyAny>,
        sheet_name: &str,
        index: Option<bool>,
    ) -> PyResult<()> {
        self.validate_new_sheet(sheet_name)?;

        // 1. PyArrow Table or RecordBatch
        if df.hasattr(intern!(py, "schema"))?
            && (df.hasattr(intern!(py, "to_batches"))? || df.hasattr(intern!(py, "num_columns"))?)
        {
            return self.write_arrow(py, df, sheet_name, true);
        }

        // 2. Polars DataFrame (or any object exposing to_arrow())
        if df.hasattr(intern!(py, "to_arrow"))?
            && df.getattr(intern!(py, "to_arrow"))?.is_callable()
        {
            let arrow_tbl = df.call_method0(intern!(py, "to_arrow"))?;
            return self.write_arrow(py, &arrow_tbl, sheet_name, true);
        }

        // 3. pandas DataFrame
        if df.hasattr(intern!(py, "columns"))? && df.hasattr(intern!(py, "index"))? {
            if df.len()? == 0 {
                return Err(PyValueError::new_err("Data cannot be empty"));
            }

            let include_index = index.unwrap_or(false);
            let target_df = if include_index {
                reset_pandas_index(py, df)?
            } else {
                df.clone()
            };

            let pa = py.import(intern!(py, "pyarrow"))?;
            let kwargs = PyDict::new(py);
            kwargs.set_item("preserve_index", false)?;
            let pa_table = pa.getattr(intern!(py, "Table"))?.call_method(
                "from_pandas",
                (target_df,),
                Some(&kwargs),
            )?;

            return self.write_arrow(py, &pa_table, sheet_name, true);
        }

        Err(PyTypeError::new_err(
            "Expected a pandas DataFrame, Polars DataFrame, pyarrow Table, or pyarrow RecordBatch",
        ))
    }

    /// Save workbook to disk (releasing the GIL during compression/I/O)
    pub fn save(&mut self, py: Python<'_>) -> PyResult<()> {
        let workbook = self
            .workbook
            .as_mut()
            .ok_or_else(|| PyRuntimeError::new_err("Workbook has already been saved"))?;
        let file_path = self.file_path.as_str();

        py.allow_threads(|| workbook.save(file_path))
            .map_err(|e| PyRuntimeError::new_err(xlsx_err("Failed to save workbook", e)))?;

        self.workbook = None;
        Ok(())
    }

    /// Save workbook to an in-memory bytes buffer (releasing the GIL)
    pub fn save_to_buffer<'py>(&mut self, py: Python<'py>) -> PyResult<Bound<'py, PyBytes>> {
        let workbook = self
            .workbook
            .as_mut()
            .ok_or_else(|| PyRuntimeError::new_err("Workbook has already been saved"))?;

        let buf = py
            .allow_threads(|| workbook.save_to_buffer())
            .map_err(|e| {
                PyRuntimeError::new_err(xlsx_err("Failed to save workbook to buffer", e))
            })?;

        self.workbook = None;
        Ok(PyBytes::new(py, &buf))
    }

    /// Close writer (save file)
    pub fn close(&mut self, py: Python<'_>) -> PyResult<()> {
        self.save(py)
    }

    /// Enter context manager
    pub fn __enter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    /// Exit context manager: save on clean exit, discard on exception
    #[pyo3(signature = (exc_type = None, _exc_val = None, _exc_tb = None))]
    pub fn __exit__(
        &mut self,
        py: Python<'_>,
        exc_type: Option<&Bound<'_, PyAny>>,
        _exc_val: Option<&Bound<'_, PyAny>>,
        _exc_tb: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<bool> {
        if exc_type.is_some() {
            self.workbook = None;
            return Ok(false);
        }
        if self.workbook.is_some() {
            self.save(py)?;
        }
        Ok(false)
    }

    /// Check if workbook is still open
    pub fn is_open(&self) -> bool {
        self.workbook.is_some()
    }

    /// Get list of sheet names that have been added
    #[getter]
    pub fn sheet_names(&self) -> Vec<String> {
        self.sheet_names.clone()
    }

    /// Get output file path
    #[getter]
    pub fn file_path(&self) -> &str {
        &self.file_path
    }
}

/// Convenient function to create Excel writer
#[pyfunction]
#[pyo3(signature = (file_path, *, constant_memory = false))]
pub fn create_excel_writer(file_path: String, constant_memory: bool) -> ExcelWriter {
    ExcelWriter::py_new(file_path, constant_memory)
}

#[cfg(test)]
mod tests {
    use super::*;
    use arrow::datatypes::Field;
    use calamine::{Data, DataType, Reader, Xlsx};
    use std::io::Cursor;

    #[test]
    fn test_parse_fixed_offset_secs() {
        assert_eq!(parse_fixed_offset_secs("UTC"), Some(0));
        assert_eq!(parse_fixed_offset_secs("Z"), Some(0));
        assert_eq!(parse_fixed_offset_secs("+08:00"), Some(8 * 3600));
        assert_eq!(parse_fixed_offset_secs("-05:30"), Some(-(5 * 3600 + 1800)));
        assert_eq!(parse_fixed_offset_secs("+0800"), Some(8 * 3600));
        assert_eq!(parse_fixed_offset_secs("Asia/Shanghai"), None);
    }

    #[test]
    fn test_validate_new_sheet() {
        let mut writer = ExcelWriter::new("test.xlsx".to_string());
        assert!(writer.validate_new_sheet("Sheet1").is_ok());
        assert!(writer.validate_new_sheet("").is_err());
        assert!(writer.validate_new_sheet(&"a".repeat(32)).is_err());
        assert!(writer.validate_new_sheet("bad/name").is_err());
        assert!(writer.validate_new_sheet("bad:name").is_err());
        assert!(writer.validate_new_sheet("bad[name]").is_err());

        writer.sheet_names.push("Sheet1".to_string());
        assert!(writer.validate_new_sheet("Sheet1").is_err());
        assert!(writer.validate_new_sheet("sheet1").is_err());

        writer.workbook = None;
        assert!(writer.validate_new_sheet("Sheet2").is_err());
    }

    #[test]
    fn test_save_to_buffer_roundtrip_bool_and_types() {
        Python::with_gil(|py| {
            let mut writer = ExcelWriter::new("unused.xlsx".to_string());
            let row1 = PyList::new(
                py,
                [
                    "Alice".into_pyobject(py).unwrap().into_any(),
                    42i64.into_pyobject(py).unwrap().into_any(),
                    3.25f64.into_pyobject(py).unwrap().into_any(),
                    true.into_pyobject(py).unwrap().to_owned().into_any(),
                    py.None().into_bound(py),
                ],
            )
            .unwrap();
            let row2 = PyList::new(
                py,
                [
                    "Bob".into_pyobject(py).unwrap().into_any(),
                    (-7i64).into_pyobject(py).unwrap().into_any(),
                    f64::NAN.into_pyobject(py).unwrap().into_any(),
                    false.into_pyobject(py).unwrap().to_owned().into_any(),
                    "ok".into_pyobject(py).unwrap().into_any(),
                ],
            )
            .unwrap();
            let data = PyList::new(py, [row1, row2]).unwrap();
            writer
                .write_sheet_data(
                    py,
                    data.as_any(),
                    "Data",
                    Some(vec![
                        "Name".into(),
                        "Int".into(),
                        "Float".into(),
                        "Bool".into(),
                        "Opt".into(),
                    ]),
                )
                .unwrap();

            let bytes = writer.save_to_buffer(py).unwrap().as_bytes().to_vec();
            assert!(!writer.is_open());

            let mut wb: Xlsx<_> = Xlsx::new(Cursor::new(bytes)).unwrap();
            let range = wb.worksheet_range("Data").unwrap();
            assert_eq!(range.get((1, 0)), Some(&Data::String("Alice".to_string())));
            assert_eq!(range.get((1, 1)), Some(&Data::Float(42.0)));
            assert_eq!(range.get((1, 2)), Some(&Data::Float(3.25)));
            assert_eq!(range.get((1, 3)), Some(&Data::Bool(true)));
            assert_eq!(range.get((1, 4)), Some(&Data::Empty));
            assert_eq!(range.get((2, 2)), Some(&Data::Empty));
            assert_eq!(range.get((2, 3)), Some(&Data::Bool(false)));
            assert_eq!(range.get((2, 4)), Some(&Data::String("ok".to_string())));
        });
    }

    #[test]
    fn test_write_batches_roundtrip_and_fixed_offset() {
        Python::with_gil(|py| {
            let schema = Arc::new(arrow::datatypes::Schema::new(vec![
                Field::new("b", ArrowDataType::Boolean, true),
                Field::new("i", ArrowDataType::Int64, true),
                Field::new("f", ArrowDataType::Float64, true),
                Field::new("s", ArrowDataType::Utf8, true),
                Field::new("d", ArrowDataType::Date32, true),
                Field::new(
                    "ts_tz",
                    ArrowDataType::Timestamp(TimeUnit::Millisecond, Some("+08:00".into())),
                    true,
                ),
            ]));
            let batch = RecordBatch::try_new(
                schema,
                vec![
                    Arc::new(BooleanArray::from(vec![Some(true), Some(false), None])),
                    Arc::new(Int64Array::from(vec![Some(10), None, Some(-5)])),
                    Arc::new(Float64Array::from(vec![Some(1.5), Some(f64::NAN), None])),
                    Arc::new(StringArray::from(vec![Some("hello"), None, Some("world")])),
                    Arc::new(Date32Array::from(vec![Some(19_723), None, Some(0)])),
                    Arc::new(
                        TimestampMillisecondArray::from(vec![Some(1_704_067_200_000), None, None])
                            .with_timezone("+08:00"),
                    ),
                ],
            )
            .unwrap();

            let mut writer = ExcelWriter::new("unused.xlsx".to_string());
            writer
                .write_batches(py, vec![batch], "Arrow", true)
                .unwrap();
            let bytes = writer.save_to_buffer(py).unwrap().as_bytes().to_vec();

            let mut wb: Xlsx<_> = Xlsx::new(Cursor::new(bytes)).unwrap();
            let range = wb.worksheet_range("Arrow").unwrap();
            assert_eq!(range.get((1, 0)), Some(&Data::Bool(true)));
            assert_eq!(range.get((2, 0)), Some(&Data::Bool(false)));
            assert_eq!(range.get((3, 0)), Some(&Data::Empty));
            assert_eq!(range.get((1, 1)), Some(&Data::Float(10.0)));
            assert_eq!(range.get((2, 2)), Some(&Data::Empty));
            assert_eq!(range.get((1, 3)), Some(&Data::String("hello".to_string())));
            assert!(matches!(range.get((1, 4)), Some(Data::DateTime(_))));
            // 2024-01-01 00:00:00 UTC + 08:00 => 2024-01-01 08:00:00
            let ts_dt = range.get((1, 5)).unwrap().as_datetime().unwrap();
            assert_eq!(ts_dt.hour(), 8);
        });
    }

    #[test]
    fn test_save_failure_keeps_workbook_open() {
        Python::with_gil(|py| {
            let mut writer =
                ExcelWriter::new("/nonexistent_dir_fastexcel_test/out.xlsx".to_string());
            let row = PyList::new(py, [1i64]).unwrap();
            let data = PyList::new(py, [row]).unwrap();
            writer
                .write_sheet_data(py, data.as_any(), "S1", None)
                .unwrap();
            assert!(writer.save(py).is_err());
            assert!(writer.is_open());
            let bytes = writer.save_to_buffer(py).unwrap().as_bytes().to_vec();
            assert!(!bytes.is_empty());
            assert!(!writer.is_open());
        });
    }
}
