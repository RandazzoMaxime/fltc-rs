//! Runs Python from Rust, and Rust from Python.
use pyo3::prelude::*;
use pyo3::types::{IntoPyDict, PyDict};

#[pyfunction]
#[pyo3(signature = (values, scale = 2))]
fn total(values: Vec<i64>, scale: i64) -> i64 {
    values.iter().sum::<i64>() * scale
}

#[pyclass]
struct Counter {
    #[pyo3(get)]
    n: usize,
}

#[pymethods]
impl Counter {
    #[new]
    fn new() -> Self {
        Counter { n: 0 }
    }
    fn add(&mut self, by: usize) {
        self.n += by;
    }
}

fn main() -> PyResult<()> {
    Python::initialize();
    Python::attach(|py| {
        let globals: Bound<PyDict> =
            [("total", wrap_pyfunction!(total, py)?.into_any()), ("Counter", py.get_type::<Counter>().into_any())]
                .into_py_dict(py)?;
        py.run(
            c"c = Counter()\nfor i in range(100):\n    c.add(i)\nout = (total(list(range(1000))), total([1, 2], scale=5), c.n)",
            Some(&globals),
            None,
        )?;
        let out: (i64, i64, usize) = globals.get_item("out")?.unwrap().extract()?;
        println!("{out:?}");
        println!("{}", py.eval(c"total('x')", Some(&globals), None).unwrap_err());
        Ok(())
    })
}
