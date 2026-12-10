use ta_core::project::Anchor;

use super::*;

fn heading(title: &str) -> Option<Anchor> {
    Some(Anchor::Heading {
        title: title.into(),
    })
}

#[test]
fn pdf_pages_become_page_anchors() {
    let bytes = pdf::testing::pdf_with_pages(
        "Guide des grilles",
        &[
            &["La grille a douze colonnes", "structure la page."],
            &["Le contraste ameliore la lisibilite."],
        ],
    );
    let doc = extract_bytes(DocKind::Pdf, &bytes).unwrap();
    assert_eq!(doc.title.as_deref(), Some("Guide des grilles"));
    assert_eq!(doc.page_count, Some(2));
    assert_eq!(doc.chunks.len(), 2);
    assert_eq!(doc.chunks[0].anchor, Some(Anchor::Page { page: 1 }));
    assert!(doc.chunks[0].text.contains("douze colonnes"), "{doc:?}");
    assert_eq!(doc.chunks[1].anchor, Some(Anchor::Page { page: 2 }));
    assert!(doc.chunks[1].text.contains("lisibilite"));
}

#[test]
fn a_pdf_without_text_or_a_broken_one_is_refused() {
    let bytes = pdf::testing::pdf_with_pages("Scan", &[&[]]);
    assert!(matches!(
        extract_bytes(DocKind::Pdf, &bytes),
        Err(DocError::Empty)
    ));
    assert!(matches!(
        extract_bytes(DocKind::Pdf, b"%PDF-1.4 garbage"),
        Err(DocError::Pdf(_))
    ));
}

#[test]
fn docx_headings_start_sections() {
    let bytes = docx::testing::docx_with(
        "Charte UI",
        &[
            ("Heading1", "Couleurs"),
            ("", "Le bleu primaire sert aux actions & aux liens."),
            ("", "Le gris sert au texte secondaire."),
            ("Titre2", "Typographie"),
            ("", "Nunito pour les titres."),
        ],
    );
    let doc = extract_bytes(DocKind::Docx, &bytes).unwrap();
    assert_eq!(doc.title.as_deref(), Some("Charte UI"));
    assert_eq!(doc.chunks.len(), 2);
    assert_eq!(doc.chunks[0].anchor, heading("Couleurs"));
    assert!(doc.chunks[0].text.contains("actions & aux liens"));
    assert!(doc.chunks[0].text.contains("texte secondaire"));
    assert_eq!(doc.chunks[1].anchor, heading("Typographie"));
    assert!(extract_bytes(DocKind::Docx, b"not a zip").is_err());
}

#[test]
fn markdown_headings_and_plain_text() {
    let md = "\u{feff}# Notes UX\n\nIntro.\n\n## Accessibilité\nContraste 4,5:1.\n```\n# pas un titre\n```\n";
    let doc = extract_text(md, true);
    assert_eq!(doc.title.as_deref(), Some("Notes UX"));
    assert_eq!(doc.chunks.len(), 2);
    assert_eq!(doc.chunks[1].anchor, heading("Accessibilité"));
    assert!(doc.chunks[1].text.contains("# pas un titre"));

    let txt = extract_text("Une ligne.\n\n# pas un titre en texte brut", false);
    assert_eq!(txt.chunks.len(), 1);
    assert_eq!(txt.chunks[0].anchor, None);
    assert!(matches!(
        extract_bytes(DocKind::Text, b"  \n\n "),
        Err(DocError::Empty)
    ));
}

#[test]
fn long_text_is_split_at_paragraphs_and_sentences() {
    let paragraph = "Une phrase assez longue pour remplir le bloc. ".repeat(40);
    let text = format!("{paragraph}\n\n{paragraph}\n\ncourt");
    let pieces = split_text(&text, 1000);
    assert!(pieces.len() >= 4, "{}", pieces.len());
    for p in &pieces {
        assert!(p.chars().count() <= 1000);
        assert!(!p.starts_with(' '));
    }
    let joined: String = pieces.concat();
    assert!(joined.contains("court"));
    // A word longer than the limit is cut anyway.
    assert_eq!(split_text(&"x".repeat(250), 100).len(), 3);
}

#[test]
fn files_are_read_by_extension() {
    let dir = std::env::temp_dir().join(format!("ta-docs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let md = dir.join("Mes notes.md");
    std::fs::write(&md, "Pas de titre ici, juste du texte.").unwrap();
    let doc = extract_file(&md).unwrap();
    assert_eq!(doc.title.as_deref(), Some("Mes notes"));
    assert_eq!(doc.kind, DocKind::Markdown);
    let odt = dir.join("x.odt");
    std::fs::write(&odt, "x").unwrap();
    assert!(matches!(extract_file(&odt), Err(DocError::Unsupported(_))));
    assert!(extract_file(&dir.join("missing.pdf")).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn web_pages_keep_the_readable_article() {
    let html = r#"<!doctype html><html><head><title>Ignored</title>
        <meta property="og:title" content="Les grilles &amp; l&#39;UI">
        <style>p { color: red }</style><script>var p = "<p>not text</p>";</script></head>
        <body><nav><a href="/">Accueil</a><a href="/blog">Blog</a></nav>
        <article>
          <h1>Les grilles</h1>
          <p>Une grille à douze colonnes aide à aligner les éléments d&eacute;finis par le design.</p>
          <div class="share">Partager</div>
          <h2>Espacements</h2>
          <p>Un espacement multiple de huit pixels garde un rythme régulier dans toute l'interface.</p>
          <ul><li>Marges de 16 pixels sur mobile</li><li>Menu</li></ul>
          <!-- <p>commentaire ignoré qui serait assez long pour passer le filtre</p> -->
          <aside><p>Publicité qui serait assez longue pour passer le filtre de longueur.</p></aside>
        </article>
        <footer><p>Mentions légales, conditions générales et autres liens de bas de page.</p></footer>
        </body></html>"#;
    let doc = extract_html(html);
    assert_eq!(doc.title.as_deref(), Some("Les grilles & l'UI"));
    let all: String = doc
        .chunks
        .iter()
        .map(|c| c.text.as_str())
        .collect::<Vec<_>>()
        .join("|");
    assert!(all.contains("douze colonnes"), "{all}");
    assert!(all.contains("définis"), "{all}");
    assert!(all.contains("- Marges de 16 pixels"), "{all}");
    for absent in [
        "Partager",
        "Accueil",
        "Menu",
        "not text",
        "Publicité",
        "Mentions",
        "commentaire",
    ] {
        assert!(!all.contains(absent), "{absent} in {all}");
    }
    assert_eq!(doc.chunks[0].anchor, heading("Les grilles"));
    assert_eq!(doc.chunks[1].anchor, heading("Espacements"));
}
