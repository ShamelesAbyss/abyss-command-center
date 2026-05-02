use colored::*;
use crossterm::event::{self, Event, KeyCode};
use serde_json::{json, Value};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
    time::{Duration, Instant},
};
use sysinfo::System;

const WALLETS_FILE: &str = "wallets.txt";
const PROJECTS_FILE: &str = "projects.txt";
const ALERTS_FILE: &str = "alerts.json";
const HYPEREVM_RPC: &str = "https://rpc.hyperliquid.xyz/evm";
const HL_INFO: &str = "https://api.hyperliquid.xyz/info";

#[derive(Clone, Debug)]
struct AlertConfig {
    hype_above: f64,
    hype_below: f64,
    btc_above: f64,
    btc_below: f64,
    eth_above: f64,
    eth_below: f64,
    rpc_latency_ms_above: u128,
    wallet_hype_below: f64,
}

impl AlertConfig {
    fn load() -> Self {
        let raw = fs::read_to_string(ALERTS_FILE).unwrap_or_default();
        let json: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);

        Self {
            hype_above: json["hype_above"].as_f64().unwrap_or(50.0),
            hype_below: json["hype_below"].as_f64().unwrap_or(20.0),
            btc_above: json["btc_above"].as_f64().unwrap_or(120000.0),
            btc_below: json["btc_below"].as_f64().unwrap_or(90000.0),
            eth_above: json["eth_above"].as_f64().unwrap_or(6000.0),
            eth_below: json["eth_below"].as_f64().unwrap_or(2500.0),
            rpc_latency_ms_above: json["rpc_latency_ms_above"].as_u64().unwrap_or(1500) as u128,
            wallet_hype_below: json["wallet_hype_below"].as_f64().unwrap_or(1.0),
        }
    }
}

fn clear() {
    print!("\x1B[2J\x1B[1;1H");
}

fn pause() {
    println!("\n{}", "Press ENTER to continue...".dimmed());
    let mut s = String::new();
    let _ = io::stdin().read_line(&mut s);
}

fn input(prompt: &str) -> String {
    print!("{}", prompt.bright_cyan());
    let _ = io::stdout().flush();

    let mut s = String::new();
    io::stdin().read_line(&mut s).unwrap_or_default();
    s.trim().to_string()
}

fn header(title: &str) {
    clear();
    println!("{}", "╔════════════════════════════════════════════════════════════╗".purple());
    println!("   {}", title.bright_cyan().bold());
    println!("{}", "╚════════════════════════════════════════════════════════════╝".purple());
}

fn banner() {
    println!("{}", "        SHAMELESABYSS // MOBILE COMMAND LAYER".bright_magenta().bold());
    println!("{}", "        HyperEVM • wallets • markets • alerts • dev tools".dimmed());
}

fn should_go_back() -> bool {
    if event::poll(Duration::from_millis(100)).unwrap_or(false) {
        if let Ok(Event::Key(key)) = event::read() {
            return matches!(key.code, KeyCode::Char('q') | KeyCode::Char('Q'));
        }
    }
    false
}

async fn coinbase_price(symbol: &str) -> Result<f64, String> {
    let url = format!("https://api.coinbase.com/v2/prices/{}-USD/spot", symbol);

    let json: Value = reqwest::get(&url)
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;

    json["data"]["amount"]
        .as_str()
        .ok_or("missing amount".to_string())?
        .parse::<f64>()
        .map_err(|e| e.to_string())
}

async fn hype_price() -> Result<f64, String> {
    let client = reqwest::Client::new();

    let json: Value = client
        .post(HL_INFO)
        .json(&json!({"type":"allMids"}))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;

    json["HYPE"]
        .as_str()
        .ok_or("HYPE not found".to_string())?
        .parse::<f64>()
        .map_err(|e| e.to_string())
}

fn read_wallets() -> Vec<(String, String)> {
    fs::read_to_string(WALLETS_FILE)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split('|').map(|s| s.trim()).collect();
            if parts.len() >= 2 {
                Some((parts[0].to_string(), parts[1].to_string()))
            } else {
                None
            }
        })
        .collect()
}

async fn hyperevm_balance(addr: &str) -> Result<f64, String> {
    let body = json!({
        "jsonrpc":"2.0",
        "method":"eth_getBalance",
        "params":[addr, "latest"],
        "id":1
    });

    let json: Value = reqwest::Client::new()
        .post(HYPEREVM_RPC)
        .json(&body)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;

    let hex = json["result"]
        .as_str()
        .ok_or("missing balance result".to_string())?;

    let wei = u128::from_str_radix(hex.trim_start_matches("0x"), 16)
        .map_err(|e| e.to_string())?;

    Ok((wei as f64) / 1e18)
}

async fn rpc_latency() -> Result<(u128, String, Option<u64>), String> {
    let body = json!({
        "jsonrpc":"2.0",
        "method":"eth_blockNumber",
        "params":[],
        "id":1
    });

    let start = Instant::now();

    let resp = reqwest::Client::new()
        .post(HYPEREVM_RPC)
        .json(&body)
        .send()
        .await
        .map_err(|e| e.to_string())?;

    let ms = start.elapsed().as_millis();
    let status = resp.status().to_string();
    let json: Value = resp.json().await.unwrap_or(Value::Null);

    let block = json["result"]
        .as_str()
        .and_then(|hex| u64::from_str_radix(hex.trim_start_matches("0x"), 16).ok());

    Ok((ms, status, block))
}

fn check_price_alert(name: &str, price: f64, above: f64, below: f64) -> Vec<String> {
    let mut alerts = Vec::new();

    if price >= above {
        alerts.push(format!("🚨 {} ABOVE target: ${:.4} >= ${:.4}", name, price, above));
    }

    if price <= below {
        alerts.push(format!("🚨 {} BELOW target: ${:.4} <= ${:.4}", name, price, below));
    }

    alerts
}

async fn alerts_check_once(show_full: bool) -> Vec<String> {
    let config = AlertConfig::load();
    let mut alerts: Vec<String> = Vec::new();

    let btc = coinbase_price("BTC").await;
    let eth = coinbase_price("ETH").await;
    let hype = hype_price().await;

    if show_full {
        println!("{}", "Price checks:".green().bold());
    }

    match btc {
        Ok(price) => {
            if show_full {
                println!("BTC: ${}", format!("{:.2}", price).yellow());
            }
            alerts.extend(check_price_alert("BTC", price, config.btc_above, config.btc_below));
        }
        Err(e) => alerts.push(format!("⚠️ BTC price check failed: {}", e)),
    }

    match eth {
        Ok(price) => {
            if show_full {
                println!("ETH: ${}", format!("{:.2}", price).yellow());
            }
            alerts.extend(check_price_alert("ETH", price, config.eth_above, config.eth_below));
        }
        Err(e) => alerts.push(format!("⚠️ ETH price check failed: {}", e)),
    }

    match hype {
        Ok(price) => {
            if show_full {
                println!("HYPE: ${}", format!("{:.4}", price).yellow());
            }
            alerts.extend(check_price_alert("HYPE", price, config.hype_above, config.hype_below));
        }
        Err(e) => alerts.push(format!("⚠️ HYPE price check failed: {}", e)),
    }

    if show_full {
        println!("\n{}", "RPC check:".green().bold());
    }

    match rpc_latency().await {
        Ok((ms, status, block)) => {
            if show_full {
                println!("HTTP: {}", status.yellow());
                println!("Latency: {} ms", ms.to_string().yellow());
                if let Some(b) = block {
                    println!("Block: {}", b.to_string().bright_green());
                }
            }

            if ms >= config.rpc_latency_ms_above {
                alerts.push(format!(
                    "🚨 HyperEVM RPC latency high: {} ms >= {} ms",
                    ms, config.rpc_latency_ms_above
                ));
            }
        }
        Err(e) => alerts.push(format!("🚨 HyperEVM RPC failed: {}", e)),
    }

    if show_full {
        println!("\n{}", "Wallet checks:".green().bold());
    }

    let wallets = read_wallets();

    for (label, addr) in wallets {
        if !addr.starts_with("0x") || addr.len() != 42 {
            alerts.push(format!("⚠️ Wallet {} has invalid address format", label));
            continue;
        }

        match hyperevm_balance(&addr).await {
            Ok(balance) => {
                if show_full {
                    println!("{}: {} HYPE", label.bright_cyan(), format!("{:.6}", balance).yellow());
                }

                if balance <= config.wallet_hype_below {
                    alerts.push(format!(
                        "🚨 Wallet {} low HYPE: {:.6} <= {:.6}",
                        label, balance, config.wallet_hype_below
                    ));
                }
            }
            Err(e) => alerts.push(format!("⚠️ Wallet {} balance check failed: {}", label, e)),
        }
    }

    alerts
}

async fn alerts_center() {
    header("ABYSS ALERTS CENTER");
    banner();
    println!();

    println!("{}", "Current alert config loaded from alerts.json".dimmed());
    println!("{}", "Edit alerts.json later to tune thresholds.".dimmed());
    println!();

    let alerts = alerts_check_once(true).await;

    println!("\n{}", "ALERT RESULTS".bright_magenta().bold());
    println!("{}", "────────────────────────────────────────────────────────────".dimmed());

    if alerts.is_empty() {
        println!("{}", "No alerts triggered. Abyss quiet.".bright_green());
    } else {
        for alert in alerts {
            println!("{}", alert.bright_red().bold());
        }
    }

    pause();
}

async fn alerts_watch_mode() {
    loop {
        header("ABYSS ALERT WATCH // LIVE");
        banner();
        println!();

        let alerts = alerts_check_once(false).await;

        if alerts.is_empty() {
            println!("{}", "No alerts triggered.".bright_green());
        } else {
            println!("{}", "ACTIVE ALERTS".bright_red().bold());
            println!("{}", "────────────────────────────────────────────────────────────".dimmed());

            for alert in alerts {
                println!("{}", alert.bright_red().bold());
            }
        }

        println!("\n{}", "[q] Back to menu | auto-refresh every 15s".dimmed());

        for _ in 0..150 {
            if should_go_back() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

async fn market_watch() {
    loop {
        header("ABYSS MARKET WATCH // LIVE");
        banner();
        println!();

        for symbol in ["BTC", "ETH", "SOL"] {
            match coinbase_price(symbol).await {
                Ok(p) => println!("{}: ${}", symbol.green().bold(), format!("{:.2}", p).yellow()),
                Err(e) => println!("{}: {} {}", symbol.red(), "failed".red(), e.dimmed()),
            }
        }

        match hype_price().await {
            Ok(p) => println!("{}: ${}", "HYPE".bright_magenta().bold(), format!("{:.4}", p).yellow()),
            Err(e) => println!("{}: {} {}", "HYPE".red(), "failed".red(), e.dimmed()),
        }

        println!("\n{}", "[q] Back to menu | auto-refresh every 5s".dimmed());

        for _ in 0..50 {
            if should_go_back() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

async fn portfolio_mode() {
    header("ABYSS PORTFOLIO MODE // HYPEREVM");
    banner();
    println!();

    let wallets = read_wallets();

    if wallets.is_empty() {
        println!("{}", "No wallets saved yet. Add wallets in Wallet Vault first.".yellow());
        pause();
        return;
    }

    let hype_usd = match hype_price().await {
        Ok(p) => p,
        Err(e) => {
            println!("{} {}", "Could not fetch HYPE price:".red(), e.dimmed());
            pause();
            return;
        }
    };

    println!("HYPE Price: ${}", format!("{:.4}", hype_usd).yellow());
    println!("{}", "────────────────────────────────────────────────────────────".dimmed());

    let mut rows: Vec<(String, String, f64, f64)> = Vec::new();
    let mut total_hype = 0.0;
    let mut total_usd = 0.0;

    for (label, addr) in wallets {
        if !addr.starts_with("0x") || addr.len() != 42 {
            rows.push((label, addr, -1.0, -1.0));
            continue;
        }

        match hyperevm_balance(&addr).await {
            Ok(balance) => {
                let usd = balance * hype_usd;
                total_hype += balance;
                total_usd += usd;
                rows.push((label, addr, balance, usd));
            }
            Err(_) => rows.push((label, addr, -1.0, -1.0)),
        }
    }

    for (label, addr, balance, usd) in rows {
        println!("{}", label.bright_cyan().bold());
        println!("  {}", addr.dimmed());

        if balance < 0.0 {
            println!("  {}", "Balance failed or invalid address".red());
        } else {
            let pct = if total_usd > 0.0 { (usd / total_usd) * 100.0 } else { 0.0 };

            println!("  HYPE: {}", format!("{:.6}", balance).yellow());
            println!("  USD:  ${}", format!("{:.2}", usd).bright_green());
            println!("  Share: {}%", format!("{:.2}", pct).bright_magenta());
        }

        println!("{}", "────────────────────────────────────────────────────────────".dimmed());
    }

    println!("{}", "PORTFOLIO TOTAL".green().bold());
    println!("Total HYPE: {}", format!("{:.6}", total_hype).yellow());
    println!("Total USD:  ${}", format!("{:.2}", total_usd).bright_green());

    pause();
}

async fn scan_wallets() {
    header("ABYSS WALLET SCAN // HYPEREVM");
    banner();
    println!();

    let wallets = read_wallets();

    if wallets.is_empty() {
        println!("{}", "No wallets saved yet.".yellow());
        pause();
        return;
    }

    let hype_usd = hype_price().await.ok();

    for (label, addr) in wallets {
        println!("{} {}", "Wallet:".green().bold(), label.bright_cyan());
        println!("Address: {}", addr.dimmed());

        if !addr.starts_with("0x") || addr.len() != 42 {
            println!("{}", "Invalid EVM address format\n".red());
            continue;
        }

        match hyperevm_balance(&addr).await {
            Ok(bal) => {
                println!("HYPE Balance: {}", format!("{:.6}", bal).yellow());

                if let Some(price) = hype_usd {
                    println!("USD Value: ${}", format!("{:.2}", bal * price).bright_green());
                }

                println!();
            }
            Err(e) => println!("{} {}\n", "Balance failed:".red(), e.dimmed()),
        }
    }

    pause();
}

fn wallet_vault() {
    loop {
        header("ABYSS WALLET VAULT");
        banner();
        println!();

        println!("{}", "[1] List wallets".green());
        println!("{}", "[2] Add wallet".green());
        println!("{}", "[3] Back".green());

        match input("\nChoose: ").as_str() {
            "1" => {
                header("SAVED WALLETS");
                let data = fs::read_to_string(WALLETS_FILE)
                    .unwrap_or_else(|_| "No wallets saved yet.\n".into());
                println!("{}", data);
                pause();
            }
            "2" => {
                let label = input("Label: ");
                let address = input("Wallet address: ");
                let line = format!("{} | {}\n", label, address);

                let mut file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(WALLETS_FILE)
                    .expect("wallet file error");

                file.write_all(line.as_bytes()).expect("wallet save error");

                println!("{}", "\nWallet saved.".bright_green());
                pause();
            }
            "3" | "q" | "Q" => break,
            _ => {
                println!("{}", "Invalid option.".red());
                pause();
            }
        }
    }
}

async fn rpc_health() {
    header("HYPEREVM RPC HEALTH");
    banner();
    println!();

    match rpc_latency().await {
        Ok((ms, status, block)) => {
            println!("RPC: {}", HYPEREVM_RPC.bright_cyan());
            println!("HTTP: {}", status.yellow());
            println!("Latency: {} ms", ms.to_string().yellow());

            if let Some(block) = block {
                println!("Latest Block: {}", block.to_string().bright_green());
            }
        }
        Err(e) => println!("{} {}", "RPC failed:".red(), e),
    }

    pause();
}

fn system_stats() {
    header("ABYSS SYSTEM STATS");
    banner();
    println!();

    let mut sys = System::new_all();
    sys.refresh_memory();

    println!("CPU: {}", "online".bright_green());
    println!(
        "Memory: {} / {} MB",
        (sys.used_memory() / 1024).to_string().yellow(),
        (sys.total_memory() / 1024).to_string().yellow()
    );
    println!("OS: {}", System::name().unwrap_or_else(|| "unknown".into()).bright_green());
    println!("Kernel: {}", System::kernel_version().unwrap_or_else(|| "unknown".into()).bright_green());
    println!("Host: {}", System::host_name().unwrap_or_else(|| "unknown".into()).bright_green());

    pause();
}

fn project_launcher() {
    loop {
        header("ABYSS PROJECT LAUNCHER");
        banner();
        println!();

        println!("{}", "[1] List projects".green());
        println!("{}", "[2] Add project path".green());
        println!("{}", "[3] Back".green());

        match input("\nChoose: ").as_str() {
            "1" => {
                header("SAVED PROJECTS");
                let data = fs::read_to_string(PROJECTS_FILE)
                    .unwrap_or_else(|_| "No projects saved yet.\n".into());
                println!("{}", data);
                pause();
            }
            "2" => {
                let label = input("Project label: ");
                let path = input("Project path: ");

                if !Path::new(&path).exists() {
                    println!("{}", "\nWarning: path does not exist yet.".yellow());
                }

                let line = format!("{} | {}\n", label, path);

                let mut file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(PROJECTS_FILE)
                    .expect("project file error");

                file.write_all(line.as_bytes()).expect("project save error");

                println!("{}", "\nProject saved.".bright_green());
                pause();
            }
            "3" | "q" | "Q" => break,
            _ => {
                println!("{}", "Invalid option.".red());
                pause();
            }
        }
    }
}

async fn one_shot_scan() {
    header("ABYSS ONE-SHOT SCAN");
    banner();
    println!();

    println!("{}", "Market snapshot:".green().bold());

    for symbol in ["BTC", "ETH", "SOL"] {
        match coinbase_price(symbol).await {
            Ok(p) => println!("{}: ${}", symbol.green(), format!("{:.2}", p).yellow()),
            Err(_) => println!("{}: {}", symbol.red(), "failed".red()),
        }
    }

    match hype_price().await {
        Ok(p) => println!("{}: ${}", "HYPE".bright_magenta(), format!("{:.4}", p).yellow()),
        Err(_) => println!("{}: {}", "HYPE".red(), "failed".red()),
    }

    println!("\n{}", "Portfolio snapshot:".green().bold());

    let wallets = read_wallets();

    if wallets.is_empty() {
        println!("{}", "No wallets saved.".yellow());
    } else {
        let hype_usd = hype_price().await.ok();
        let mut total_hype = 0.0;

        for (label, addr) in wallets {
            match hyperevm_balance(&addr).await {
                Ok(bal) => {
                    total_hype += bal;
                    println!("{}: {} HYPE", label.bright_cyan(), format!("{:.6}", bal).yellow());
                }
                Err(_) => println!("{}: {}", label.red(), "failed".red()),
            }
        }

        println!("Total HYPE: {}", format!("{:.6}", total_hype).yellow());

        if let Some(price) = hype_usd {
            println!("Total USD: ${}", format!("{:.2}", total_hype * price).bright_green());
        }
    }

    println!("\n{}", "HyperEVM RPC:".green().bold());

    match rpc_latency().await {
        Ok((ms, status, _block)) => println!(
            "Status: {} | Latency: {} ms",
            status.yellow(),
            ms.to_string().yellow()
        ),
        Err(e) => println!("{} {}", "failed".red(), e),
    }

    pause();
}

#[tokio::main]
async fn main() {
    loop {
        header("ABYSS COMMAND CENTER V5");
        banner();
        println!();

        println!("{}", "[1] Market Watch LIVE".green());
        println!("{}", "[2] Portfolio Mode".bright_green().bold());
        println!("{}", "[3] Alerts Center".bright_red().bold());
        println!("{}", "[4] Alert Watch LIVE".red());
        println!("{}", "[5] One-Shot Scan".green());
        println!("{}", "[6] Wallet Vault".green());
        println!("{}", "[7] Scan Wallet Balances".green());
        println!("{}", "[8] HyperEVM RPC Health".green());
        println!("{}", "[9] System Stats".green());
        println!("{}", "[10] Project Launcher".green());
        println!("{}", "[q] Quit".red());

        match input("\nChoose module: ").as_str() {
            "1" => market_watch().await,
            "2" => portfolio_mode().await,
            "3" => alerts_center().await,
            "4" => alerts_watch_mode().await,
            "5" => one_shot_scan().await,
            "6" => wallet_vault(),
            "7" => scan_wallets().await,
            "8" => rpc_health().await,
            "9" => system_stats(),
            "10" => project_launcher(),
            "q" | "Q" => {
                println!("{}", "\nAbyss Core shutting down.".purple());
                break;
            }
            _ => {
                println!("{}", "Invalid option.".red());
                pause();
            }
        }
    }
}
