use clap::{Arg, ArgAction, Command};

fn main() {
    let cmd = Command::new("eco")
        .arg(Arg::new("verbose").short('v').action(ArgAction::Count))
        .arg(Arg::new("name").long("name").default_value("world"))
        .subcommand(Command::new("add").arg(Arg::new("n").num_args(1..).value_parser(clap::value_parser!(i64))));
    for line in ["eco -vvv --name x add 1 2 3", "eco", "eco --nmae y"] {
        match cmd.clone().try_get_matches_from(line.split(' ')) {
            Ok(m) => {
                let sum: i64 = m
                    .subcommand_matches("add")
                    .and_then(|s| s.get_many::<i64>("n"))
                    .map_or(0, |n| n.sum());
                println!("{} {:?} {sum}", m.get_count("verbose"), m.get_one::<String>("name"));
            }
            Err(e) => println!("{:?}", e.kind()),
        }
    }
}
