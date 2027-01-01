use geojson::GeoJson;

fn main() {
    let text = r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"a","n":3},
        "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,0]]]}},
        {"type":"Feature","properties":null,"geometry":{"type":"Point","coordinates":[9.15,42.3]}}]}"#;
    let parsed: GeoJson = text.parse().unwrap();
    println!("{parsed}");
    println!("{:?}", parsed);
    println!("{}", "{\"type\":\"Nope\"}".parse::<GeoJson>().unwrap_err());
}
