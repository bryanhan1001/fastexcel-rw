use std::{cmp, collections::HashMap};

use arrow::{pyarrow::ToPyArrow, record_batch::RecordBatch};
use calamine::{Data, Range, Table};
use pyo3::{pyclass, pymethods, Bound, IntoPyObjectExt, PyAny, PyObject, PyResult, Python};

use crate::{
    data::{record_batch_from_range_and_columns, record_batch_from_range_and_columns_with_errors},
    error::{ErrorContext, FastExcelError, FastExcelErrorKind, FastExcelResult},
    types::{
        dtype::{DTypeCoercion, DTypes},
        python::excelsheet::column_info::finalize_column_info,
    },
    utils::schema::get_schema_sample_rows,
};

use super::excelsheet::{
    column_info::{build_available_columns_info, AvailableColumns, ColumnInfo},
    Header, Pagination, SelectedColumns,
};

#[pyclass(name = "_ExcelTable")]
pub(crate) struct ExcelTable {
    #[pyo3(get)]
    name: String,
    #[pyo3(get)]
    sheet_name: String,
    selected_columns: Vec<ColumnInfo>,
    available_columns: AvailableColumns,
    table: Table<Data>,
    header: Header,
    pagination: Pagination,
    schema_sample_rows: Option<usize>,
    dtypes: Option<DTypes>,
    dtype_coercion: DTypeCoercion,
    height: Option<usize>,
    total_height: Option<usize>,
    width: Option<usize>,
}

impl ExcelTable {
    pub(crate) fn try_new(
        table: Table<Data>,
        header: Header,
        pagination: Pagination,
        schema_sample_rows: Option<usize>,
        dtype_coercion: DTypeCoercion,
        selected_columns: SelectedColumns,
        dtypes: Option<DTypes>,
    ) -> FastExcelResult<Self> {
        let available_columns_info =
            build_available_columns_info(table.data(), &selected_columns, &header)?;
        let selected_columns_info = selected_columns.select_columns(available_columns_info)?;

        let mut excel_table = ExcelTable {
            name: table.name().to_owned(),
            sheet_name: table.sheet_name().to_owned(),
            available_columns: AvailableColumns::Pending(selected_columns),
            // Empty vec as it'll be replaced
            selected_columns: Vec::with_capacity(0),
            table,
            header,
            pagination,
            schema_sample_rows,
            dtypes,
            dtype_coercion,
            height: None,
            total_height: None,
            width: None,
        };

        let row_limit = excel_table.schema_sample_rows();

        // Finalizing column info
        let selected_columns = finalize_column_info(
            selected_columns_info,
            excel_table.data(),
            excel_table.offset(),
            row_limit,
            excel_table.dtypes.as_ref(),
            &excel_table.dtype_coercion,
        )?;

        // Figure out dtype for every column
        excel_table.selected_columns = selected_columns;

        Ok(excel_table)
    }

    pub(crate) fn data(&self) -> &Range<Data> {
        self.table.data()
    }

    fn schema_sample_rows(&self) -> usize {
        get_schema_sample_rows(self.schema_sample_rows, self.offset(), self.limit())
    }

    fn ensure_available_columns_loaded(&mut self) -> FastExcelResult<()> {
        let available_columns = match &self.available_columns {
            AvailableColumns::Pending(selected_columns) => {
                let available_columns_info = build_available_columns_info(
                    self.table.data(),
                    selected_columns,
                    &self.header,
                )?;
                let selected_by_idx: HashMap<usize, &ColumnInfo> = self
                    .selected_columns
                    .iter()
                    .map(|col| (col.index(), col))
                    .collect();
                let sample_limit = self.schema_sample_rows();
                let offset = self.offset();
                let mut final_info = Vec::with_capacity(available_columns_info.len());
                for col_info in available_columns_info {
                    if let Some(&existing) = selected_by_idx.get(&col_info.index()) {
                        final_info.push(existing.clone());
                    } else {
                        final_info.push(col_info.finish(
                            self.data(),
                            offset,
                            sample_limit,
                            self.dtypes.as_ref(),
                            &self.dtype_coercion,
                        )?);
                    }
                }
                AvailableColumns::Loaded(final_info)
            }
            AvailableColumns::Loaded(_) => return Ok(()),
        };

        self.available_columns = available_columns;
        Ok(())
    }

    fn load_available_columns(&mut self) -> FastExcelResult<&[ColumnInfo]> {
        self.ensure_available_columns_loaded()?;
        self.available_columns.as_loaded()
    }
}

impl TryFrom<&ExcelTable> for RecordBatch {
    type Error = FastExcelError;

    fn try_from(table: &ExcelTable) -> FastExcelResult<Self> {
        let offset = table.offset();
        let limit = table.limit();

        record_batch_from_range_and_columns(&table.selected_columns, table.data(), offset, limit)
            .with_context(|| {
                format!(
                    "could not convert table {table} in sheet {sheet} to RecordBatch",
                    table = &table.name,
                    sheet = &table.sheet_name
                )
            })
    }
}

#[pymethods]
impl ExcelTable {
    #[getter]
    pub fn offset(&self) -> usize {
        self.header.offset() + self.pagination.offset()
    }

    #[getter]
    pub(crate) fn limit(&self) -> usize {
        let upper_bound = self.data().height();
        if let Some(n_rows) = self.pagination.n_rows() {
            return cmp::min(self.offset().saturating_add(n_rows), upper_bound);
        }

        upper_bound
    }

    #[getter]
    pub fn selected_columns(&self) -> Vec<ColumnInfo> {
        self.selected_columns.clone()
    }

    pub fn available_columns<'p>(
        &'p mut self,
        _py: Python<'p>,
    ) -> FastExcelResult<Vec<ColumnInfo>> {
        self.load_available_columns().map(|cols| cols.to_vec())
    }

    #[getter]
    pub fn specified_dtypes(&self, _py: Python<'_>) -> Option<&DTypes> {
        self.dtypes.as_ref()
    }

    #[getter]
    pub fn width(&mut self) -> usize {
        self.width.unwrap_or_else(|| {
            let width = self.data().width();
            self.width = Some(width);
            width
        })
    }

    #[getter]
    pub fn height(&mut self) -> usize {
        self.height.unwrap_or_else(|| {
            let height = self.limit().saturating_sub(self.offset());
            self.height = Some(height);
            height
        })
    }

    #[getter]
    pub fn total_height(&mut self) -> usize {
        self.total_height.unwrap_or_else(|| {
            let total_height = self.data().height().saturating_sub(self.header.offset());
            self.total_height = Some(total_height);
            total_height
        })
    }

    pub fn to_arrow(&self, py: Python<'_>) -> FastExcelResult<PyObject> {
        py.allow_threads(|| RecordBatch::try_from(self))
            .with_context(|| {
                format!(
                    "could not create RecordBatch from table \"{}\"",
                    self.name
                )
            })
            .and_then(|rb| {
                rb.to_pyarrow(py)
                    .map_err(|err| FastExcelErrorKind::ArrowError(err.to_string()).into())
            })
            .with_context(|| {
                format!(
                    "could not convert RecordBatch to pyarrow for table \"{table}\" in sheet \"{sheet}\"",
                    table = self.name, sheet = self.sheet_name
                )
            })
    }

    pub fn to_arrow_with_errors<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let offset = self.offset();
        let limit = self.limit();

        let (rb, errors) = py
            .allow_threads(|| {
                record_batch_from_range_and_columns_with_errors(
                    &self.selected_columns,
                    self.data(),
                    offset,
                    limit,
                )
            })
            .with_context(|| {
                format!("could not create RecordBatch from table \"{}\"", self.name)
            })?;

        let rb = rb
            .to_pyarrow(py)
            .map_err(|err| FastExcelErrorKind::ArrowError(err.to_string()).into())
            .with_context(|| {
                format!(
                    "could not convert RecordBatch to pyarrow for table \"{table}\" in sheet \"{sheet}\"",
                    table = self.name, sheet = self.sheet_name
                )
            })?;
        (rb, errors).into_bound_py_any(py)
    }

    pub fn __repr__(&self) -> String {
        format!(
            "ExcelTable<{sheet}/{name}>",
            sheet = self.sheet_name,
            name = self.name
        )
    }
}
