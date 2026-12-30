use std::fmt::{Debug, Write};
use std::sync::Arc;

use arrow::{
    array::{
        Array, BooleanBuilder, Date32Builder, DurationMillisecondBuilder, Float64Builder,
        Int64Builder, NullArray, RecordBatch, StringBuilder, TimestampMillisecondBuilder,
    },
    datatypes::{Field, Schema},
};
use calamine::{CellType, Data as CalData, DataRef as CalDataRef, DataType, Range};
use chrono::NaiveDate;

use crate::{
    error::{ErrorContext, FastExcelErrorKind, FastExcelResult},
    types::{
        dtype::{excel_float_to_string_into, get_dtype_for_column, DType, DTypeCoercion},
        python::excelsheet::column_info::ColumnInfo,
        python::excelsheet::{CellError, CellErrors},
    },
};

#[derive(Debug)]
pub(crate) enum ExcelSheetData<'r> {
    Owned(Range<CalData>),
    Ref(Range<CalDataRef<'r>>),
}

impl ExcelSheetData<'_> {
    pub(crate) fn width(&self) -> usize {
        match self {
            ExcelSheetData::Owned(range) => range.width(),
            ExcelSheetData::Ref(range) => range.width(),
        }
    }

    pub(crate) fn height(&self) -> usize {
        match self {
            ExcelSheetData::Owned(range) => range.height(),
            ExcelSheetData::Ref(range) => range.height(),
        }
    }

    pub(super) fn get_as_string(&self, pos: (usize, usize)) -> Option<String> {
        match self {
            ExcelSheetData::Owned(range) => range.get(pos).and_then(|data| data.as_string()),
            ExcelSheetData::Ref(range) => range.get(pos).and_then(|data| data.as_string()),
        }
    }

    pub(crate) fn dtype_for_column(
        &self,
        start_row: usize,
        end_row: usize,
        col: usize,
        dtype_coercion: &DTypeCoercion,
    ) -> FastExcelResult<DType> {
        match self {
            ExcelSheetData::Owned(data) => {
                get_dtype_for_column(data, start_row, end_row, col, dtype_coercion)
            }
            ExcelSheetData::Ref(data) => {
                get_dtype_for_column(data, start_row, end_row, col, dtype_coercion)
            }
        }
    }
}

impl From<Range<CalData>> for ExcelSheetData<'_> {
    fn from(range: Range<CalData>) -> Self {
        Self::Owned(range)
    }
}

impl<'a> From<Range<CalDataRef<'a>>> for ExcelSheetData<'a> {
    fn from(range: Range<CalDataRef<'a>>) -> Self {
        Self::Ref(range)
    }
}

enum ColumnBuilder {
    Null {
        len: usize,
    },
    Bool {
        builder: BooleanBuilder,
        errors: Vec<CellError>,
    },
    Int {
        builder: Int64Builder,
        errors: Vec<CellError>,
    },
    Float {
        builder: Float64Builder,
        errors: Vec<CellError>,
    },
    String {
        builder: StringBuilder,
        errors: Vec<CellError>,
    },
    Date {
        builder: Date32Builder,
        errors: Vec<CellError>,
    },
    DateTime {
        builder: TimestampMillisecondBuilder,
        errors: Vec<CellError>,
    },
    Duration {
        builder: DurationMillisecondBuilder,
        errors: Vec<CellError>,
    },
}

#[inline]
fn convert_cell<DT: CellType + DataType + Debug, T, const COLLECT_ERRORS: bool>(
    cell: Option<&DT>,
    row: usize,
    col: usize,
    offset: usize,
    expected: &str,
    errors: &mut Vec<CellError>,
    convert: impl FnOnce(&DT) -> Option<T>,
) -> Option<T> {
    let cell = cell?;
    if COLLECT_ERRORS && cell.is_empty() {
        return None;
    }
    match convert(cell) {
        Some(value) => Some(value),
        None => {
            if COLLECT_ERRORS {
                errors.push(CellError {
                    position: (row, col),
                    row_offset: offset,
                    detail: format!("Expected {expected} but got '{cell:?}'"),
                });
            }
            None
        }
    }
}

impl ColumnBuilder {
    fn new(dtype: DType, len: usize) -> Self {
        match dtype {
            DType::Null => Self::Null { len },
            DType::Bool => Self::Bool {
                builder: BooleanBuilder::with_capacity(len),
                errors: Vec::new(),
            },
            DType::Int => Self::Int {
                builder: Int64Builder::with_capacity(len),
                errors: Vec::new(),
            },
            DType::Float => Self::Float {
                builder: Float64Builder::with_capacity(len),
                errors: Vec::new(),
            },
            DType::String => Self::String {
                builder: StringBuilder::with_capacity(len, len.saturating_mul(8)),
                errors: Vec::new(),
            },
            DType::Date => Self::Date {
                builder: Date32Builder::with_capacity(len),
                errors: Vec::new(),
            },
            DType::DateTime => Self::DateTime {
                builder: TimestampMillisecondBuilder::with_capacity(len),
                errors: Vec::new(),
            },
            DType::Duration => Self::Duration {
                builder: DurationMillisecondBuilder::with_capacity(len),
                errors: Vec::new(),
            },
        }
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn push<DT: CellType + DataType + Debug, const COLLECT_ERRORS: bool>(
        &mut self,
        cell: Option<&DT>,
        row: usize,
        col: usize,
        offset: usize,
        epoch: NaiveDate,
        buf: &mut String,
    ) {
        match self {
            Self::Null { .. } => {}
            Self::Bool { builder, errors } => {
                let val = convert_cell::<DT, bool, COLLECT_ERRORS>(
                    cell,
                    row,
                    col,
                    offset,
                    "boolean",
                    errors,
                    |c| {
                        if let Some(b) = c.get_bool() {
                            Some(b)
                        } else if let Some(i) = c.get_int() {
                            Some(i != 0)
                        } else {
                            c.get_float().map(|f| f != 0.0)
                        }
                    },
                );
                builder.append_option(val);
            }
            Self::Int { builder, errors } => {
                let val = convert_cell::<DT, i64, COLLECT_ERRORS>(
                    cell,
                    row,
                    col,
                    offset,
                    "int",
                    errors,
                    DataType::as_i64,
                );
                builder.append_option(val);
            }
            Self::Float { builder, errors } => {
                let val = convert_cell::<DT, f64, COLLECT_ERRORS>(
                    cell,
                    row,
                    col,
                    offset,
                    "float",
                    errors,
                    DataType::as_f64,
                );
                builder.append_option(val);
            }
            Self::String { builder, errors } => {
                let Some(cell) = cell else {
                    builder.append_null();
                    return;
                };
                if COLLECT_ERRORS && cell.is_empty() {
                    builder.append_null();
                } else if cell.is_string() {
                    if let Some(s) = cell.get_string() {
                        builder.append_value(s);
                    } else {
                        builder.append_null();
                    }
                } else if cell.is_datetime() {
                    if let Some(dt) = cell.get_datetime().and_then(|dt| dt.as_datetime()) {
                        buf.clear();
                        let _ = write!(buf, "{dt}");
                        builder.append_value(&*buf);
                    } else {
                        builder.append_null();
                    }
                } else if cell.is_datetime_iso() {
                    if let Some(s) = cell.get_datetime_iso() {
                        builder.append_value(s);
                    } else {
                        builder.append_null();
                    }
                } else if cell.is_bool() {
                    if let Some(b) = cell.get_bool() {
                        builder.append_value(if b { "true" } else { "false" });
                    } else {
                        builder.append_null();
                    }
                } else if cell.is_float() {
                    if let Some(f) = cell.get_float() {
                        excel_float_to_string_into(f, buf);
                        builder.append_value(&*buf);
                    } else {
                        builder.append_null();
                    }
                } else {
                    match cell.as_string() {
                        Some(value) => builder.append_value(&value),
                        None => {
                            if COLLECT_ERRORS && !cell.is_empty() {
                                errors.push(CellError {
                                    position: (row, col),
                                    row_offset: offset,
                                    detail: format!("Expected string but got '{cell:?}'"),
                                });
                            }
                            builder.append_null();
                        }
                    }
                }
            }
            Self::Date { builder, errors } => {
                let val = convert_cell::<DT, NaiveDate, COLLECT_ERRORS>(
                    cell,
                    row,
                    col,
                    offset,
                    "date",
                    errors,
                    DataType::as_date,
                )
                .and_then(|date| i32::try_from(date.signed_duration_since(epoch).num_days()).ok());
                builder.append_option(val);
            }
            Self::DateTime { builder, errors } => {
                let val = convert_cell::<DT, chrono::NaiveDateTime, COLLECT_ERRORS>(
                    cell,
                    row,
                    col,
                    offset,
                    "datetime",
                    errors,
                    DataType::as_datetime,
                )
                .map(|dt| dt.and_utc().timestamp_millis());
                builder.append_option(val);
            }
            Self::Duration { builder, errors } => {
                let val = convert_cell::<DT, i64, COLLECT_ERRORS>(
                    cell,
                    row,
                    col,
                    offset,
                    "duration",
                    errors,
                    |c| c.as_duration().map(|d| d.num_milliseconds()),
                );
                builder.append_option(val);
            }
        }
    }

    fn append_null(&mut self) {
        match self {
            Self::Null { .. } => {}
            Self::Bool { builder, .. } => builder.append_null(),
            Self::Int { builder, .. } => builder.append_null(),
            Self::Float { builder, .. } => builder.append_null(),
            Self::String { builder, .. } => builder.append_null(),
            Self::Date { builder, .. } => builder.append_null(),
            Self::DateTime { builder, .. } => builder.append_null(),
            Self::Duration { builder, .. } => builder.append_null(),
        }
    }

    fn finish(self) -> (Arc<dyn Array>, Vec<CellError>) {
        match self {
            Self::Null { len } => (Arc::new(NullArray::new(len)), Vec::new()),
            Self::Bool {
                mut builder,
                errors,
            } => (Arc::new(builder.finish()), errors),
            Self::Int {
                mut builder,
                errors,
            } => (Arc::new(builder.finish()), errors),
            Self::Float {
                mut builder,
                errors,
            } => (Arc::new(builder.finish()), errors),
            Self::String {
                mut builder,
                errors,
            } => (Arc::new(builder.finish()), errors),
            Self::Date {
                mut builder,
                errors,
            } => (Arc::new(builder.finish()), errors),
            Self::DateTime {
                mut builder,
                errors,
            } => (Arc::new(builder.finish()), errors),
            Self::Duration {
                mut builder,
                errors,
            } => (Arc::new(builder.finish()), errors),
        }
    }
}

/// Converts a list of ColumnInfo to an arrow Schema
pub(crate) fn selected_columns_to_schema(columns: &[ColumnInfo]) -> Schema {
    let fields: Vec<_> = columns.iter().map(Into::<Field>::into).collect();
    Schema::new(fields)
}

/// Creates an arrow RecordBatch from an Iterator over (column_name, column data tuples).
/// `schema_fn` is only invoked when the iterator is empty.
pub(crate) fn record_batch_from_name_array_iterator<
    'a,
    I: Iterator<Item = (&'a str, Arc<dyn Array>)>,
>(
    iter: I,
    schema_fn: impl FnOnce() -> Schema,
) -> FastExcelResult<RecordBatch> {
    let mut iter = iter.peekable();
    // If the iterable is empty, try_from_iter returns an Err
    if iter.peek().is_none() {
        Ok(RecordBatch::new_empty(Arc::new(schema_fn())))
    } else {
        // We use `try_from_iter_with_nullable` because `try_from_iter` relies on `array.null_count() > 0;`
        // to determine if the array is nullable. This is not the case for `NullArray` which has no nulls.
        RecordBatch::try_from_iter_with_nullable(iter.map(|(field_name, array)| {
            let nullable = array.is_nullable();
            (field_name, array, nullable)
        }))
        .map_err(|err| FastExcelErrorKind::ArrowError(err.to_string()).into())
        .with_context(|| "could not create RecordBatch from iterable")
    }
}

/// Builds an Arrow `RecordBatch` in a single row-major pass over `Range` for optimal cache locality.
fn build_record_batch_from_range<DT: CellType + DataType + Debug, const COLLECT_ERRORS: bool>(
    columns: &[ColumnInfo],
    data: &Range<DT>,
    offset: usize,
    limit: usize,
) -> FastExcelResult<(RecordBatch, Vec<CellError>)> {
    if columns.is_empty() {
        return Ok((
            RecordBatch::new_empty(Arc::new(selected_columns_to_schema(columns))),
            Vec::new(),
        ));
    }

    let len = limit.saturating_sub(offset);
    let mut builders: Vec<(usize, ColumnBuilder)> = columns
        .iter()
        .map(|col_info| (col_info.index(), ColumnBuilder::new(*col_info.dtype(), len)))
        .collect();

    if len > 0 {
        let epoch = NaiveDate::from_ymd_opt(1970, 1, 1).unwrap();
        let mut buf = String::with_capacity(32);
        let mut rows_seen = 0usize;

        for (rel_row, row_slice) in data.rows().skip(offset).take(len).enumerate() {
            let row = offset + rel_row;
            rows_seen += 1;
            for (col_idx, col_builder) in &mut builders {
                col_builder.push::<DT, COLLECT_ERRORS>(
                    row_slice.get(*col_idx),
                    row,
                    *col_idx,
                    offset,
                    epoch,
                    &mut buf,
                );
            }
        }

        if rows_seen < len {
            for _ in rows_seen..len {
                for (_, col_builder) in &mut builders {
                    col_builder.append_null();
                }
            }
        }
    }

    let mut cell_errors = Vec::new();
    let mut named_arrays: Vec<(&str, Arc<dyn Array>)> = Vec::with_capacity(columns.len());
    for (col_info, (_, col_builder)) in columns.iter().zip(builders.into_iter()) {
        let (array, col_errors) = col_builder.finish();
        if COLLECT_ERRORS {
            cell_errors.extend(col_errors);
        }
        named_arrays.push((col_info.name.as_str(), array));
    }

    let record_batch = record_batch_from_name_array_iterator(named_arrays.into_iter(), || {
        selected_columns_to_schema(columns)
    })?;

    Ok((record_batch, cell_errors))
}

/// Creates an arrow `RecordBatch` directly from a calamine `Range`.
pub(crate) fn record_batch_from_range_and_columns<DT: CellType + DataType + Debug>(
    columns: &[ColumnInfo],
    data: &Range<DT>,
    offset: usize,
    limit: usize,
) -> FastExcelResult<RecordBatch> {
    let (rb, _) = build_record_batch_from_range::<DT, false>(columns, data, offset, limit)?;
    Ok(rb)
}

/// Creates an arrow `RecordBatch` and `CellErrors` directly from a calamine `Range`.
pub(crate) fn record_batch_from_range_and_columns_with_errors<DT: CellType + DataType + Debug>(
    columns: &[ColumnInfo],
    data: &Range<DT>,
    offset: usize,
    limit: usize,
) -> FastExcelResult<(RecordBatch, CellErrors)> {
    let (rb, errors) = build_record_batch_from_range::<DT, true>(columns, data, offset, limit)?;
    Ok((rb, CellErrors { errors }))
}

/// Creates an arrow `RecordBatch` from `ExcelSheetData`. Expects the following parameters:
/// * `columns`: a slice of `ColumnInfo`, representing the columns that should be extracted from the range
/// * `data`: the sheets data, as an `ExcelSheetData`
/// * `offset`: the row index at which to start
/// * `limit`: the row index at which to stop (excluded)
pub(crate) fn record_batch_from_data_and_columns(
    columns: &[ColumnInfo],
    data: &ExcelSheetData,
    offset: usize,
    limit: usize,
) -> FastExcelResult<RecordBatch> {
    match data {
        ExcelSheetData::Owned(range) => {
            record_batch_from_range_and_columns(columns, range, offset, limit)
        }
        ExcelSheetData::Ref(range) => {
            record_batch_from_range_and_columns(columns, range, offset, limit)
        }
    }
}

pub(crate) fn record_batch_from_data_and_columns_with_errors(
    columns: &[ColumnInfo],
    data: &ExcelSheetData,
    offset: usize,
    limit: usize,
) -> FastExcelResult<(RecordBatch, CellErrors)> {
    match data {
        ExcelSheetData::Owned(range) => {
            record_batch_from_range_and_columns_with_errors(columns, range, offset, limit)
        }
        ExcelSheetData::Ref(range) => {
            record_batch_from_range_and_columns_with_errors(columns, range, offset, limit)
        }
    }
}
