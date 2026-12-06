//! Writes one file of each kind to a folder, to open them in Office:
//! `cargo run -p buro-documents --example sample -- <pasta>`.

use buro_documents::{render, Kind, Source};

const MD: &str = "# Plano de Vendas 2027\n\nPreparado pela equipe comercial — versão **final**.\n\n## Metas\n\n- Crescer *20%* no Sul\n- Abrir duas lojas\n  - Curitiba\n  - Porto Alegre\n- Contratar 5 vendedores\n\n1. Primeiro trimestre\n2. Segundo trimestre\n\n## Números\n\n| Região | Vendas | Meta | Crescimento |\n|---|---:|---:|---:|\n| Norte | 1.200,50 | R$ 1.500,00 | 12% |\n| Sul | 980 | R$ 1.400,00 | 20% |\n| Total | =SOMA(B2:B3) | =SOMA(C2:C3) | =MÉDIA(D2:D3) |\n\n## Observações\n\n> Valores em milhares de reais.\n\n```\nfórmula: total = norte + sul\n```\n\nAção, coração, € e “aspas” & <símbolos>.\n";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args().nth(1).ok_or("pasta de saída")?;
    let src = Source {
        markdown: MD.into(),
        ..Source::default()
    };
    for (kind, ext) in [
        (Kind::Word, "docx"),
        (Kind::Excel, "xlsx"),
        (Kind::PowerPoint, "pptx"),
        (Kind::Pdf, "pdf"),
    ] {
        let path = std::path::Path::new(&dir).join(format!("amostra.{ext}"));
        std::fs::write(&path, render(kind, &src)?)?;
        println!("{}", path.display());
    }
    Ok(())
}
