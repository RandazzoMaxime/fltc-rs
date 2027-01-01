use rusqlite::{Connection, params};

fn main() -> rusqlite::Result<()> {
    let db = Connection::open_in_memory()?;
    db.execute_batch("create table t(id integer primary key, name text, x real)")?;
    for i in 0..100 {
        db.execute("insert into t(name, x) values (?1, ?2)", params![format!("n{}", i % 7), f64::from(i) / 3.0])?;
    }
    let mut stmt = db.prepare("select name, count(*), sum(x) from t group by name order by name")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, f64>(2)?)))?;
    for row in rows {
        println!("{:?}", row?);
    }
    println!("{:?}", db.execute("select * from nope", []).map_err(|e| e.to_string()));
    Ok(())
}
