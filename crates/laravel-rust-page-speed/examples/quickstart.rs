//! Quick start: optimizes an HTML page with the default pipeline.
//!
//! CI builds and runs this example, and the README shows the same code.

use laravel_rust_page_speed::Pipeline;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let html = r#"<!DOCTYPE html>
<html>
<head>
    <!-- meta comment -->
    <title>Welcome</title>
</head>
<body>
    <div style="color: red; padding: 10px;">
        <a href="https://example.com/docs">Docs</a>
    </div>
    <form method="get">
        <input type="text" disabled="true"/>
    </form>
    <script src="https://cdn.example.com/app.js"></script>
</body>
</html>"#;

    let optimized = Pipeline::default().run(html)?;
    println!("{optimized}");
    Ok(())
}
