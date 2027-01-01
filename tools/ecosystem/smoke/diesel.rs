use diesel::prelude::*;
use diesel::sql_query;

diesel::table! {
    users (id) {
        id -> Integer,
        name -> Text,
        score -> Double,
        team -> Nullable<Text>,
    }
}

#[derive(Queryable, Selectable, Debug)]
#[diesel(table_name = users)]
struct User {
    id: i32,
    name: String,
    score: f64,
    team: Option<String>,
}

#[derive(Insertable)]
#[diesel(table_name = users)]
struct NewUser<'a> {
    name: &'a str,
    score: f64,
    team: Option<&'a str>,
}

fn main() {
    let mut db = SqliteConnection::establish(":memory:").unwrap();
    sql_query("create table users(id integer primary key, name text not null, score double not null, team text)")
        .execute(&mut db)
        .unwrap();
    for i in 0..30 {
        let name = format!("u{i}");
        let new = NewUser { name: &name, score: f64::from(i * 7 % 11), team: (i % 3 == 0).then_some("red") };
        diesel::insert_into(users::table).values(&new).execute(&mut db).unwrap();
    }
    let best: Vec<User> = users::table
        .filter(users::score.gt(8.0).or(users::team.is_not_null()))
        .order((users::score.desc(), users::id.asc()))
        .limit(5)
        .select(User::as_select())
        .load(&mut db)
        .unwrap();
    println!("{best:?}");
    let counts: Vec<(Option<String>, i64)> =
        users::table.group_by(users::team).select((users::team, diesel::dsl::count_star())).load(&mut db).unwrap();
    println!("{counts:?}");
    println!("{}", sql_query("select * from nope").execute(&mut db).unwrap_err());
}
