//! Troca manual dos códigos: por texto no terminal ou por arquivos em testes.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};

const OFFER: &str = "offer.txt";
const ANSWER: &str = "answer.txt";
const FILE_TIMEOUT: Duration = Duration::from_secs(120);

pub fn offer(code: &str, exchange: Option<&Path>) -> Result<String> {
    if let Some(folder) = exchange {
        publish(&folder.join(OFFER), code)?;
        return wait_file(&folder.join(ANSWER));
    }
    println!("Envie este convite só para quem vai assistir (vale 15 minutos):\n\n{code}\n");
    println!("Cole aqui a resposta recebida e pressione Enter:");
    read_code()
}

pub fn read_offer(exchange: Option<&Path>) -> Result<String> {
    if let Some(folder) = exchange {
        return wait_file(&folder.join(OFFER));
    }
    println!("Cole o convite e pressione Enter:");
    read_code()
}

pub fn send_answer(code: &str, exchange: Option<&Path>) -> Result<()> {
    if let Some(folder) = exchange {
        return publish(&folder.join(ANSWER), code);
    }
    println!("\nDevolva esta resposta a quem está compartilhando:\n\n{code}\n");
    println!("Aguardando a conexão...");
    Ok(())
}

fn read_code() -> Result<String> {
    for line in std::io::stdin().lines() {
        let line = line?;
        if !line.trim().is_empty() {
            return Ok(line);
        }
    }
    bail!("nenhum código informado")
}

/// Grava e renomeia, para o outro processo nunca ler um arquivo pela metade.
fn publish(path: &Path, code: &str) -> Result<()> {
    let partial = path.with_extension("tmp");
    std::fs::write(&partial, code).with_context(|| format!("gravar {}", partial.display()))?;
    std::fs::rename(&partial, path).with_context(|| format!("publicar {}", path.display()))
}

fn wait_file(path: &Path) -> Result<String> {
    let started = std::time::Instant::now();
    while started.elapsed() < FILE_TIMEOUT {
        if path.exists() {
            return Ok(std::fs::read_to_string(path)?);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    bail!("{} não apareceu", path.display())
}
