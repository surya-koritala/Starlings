//! `starlings peer add|list|remove|send`: the registry of peer gateways
//! (`kernel::peers`) and messages to them.

use std::io::Read;
use std::time::Duration;

use kernel::peers::{self, Peer, PeerRegistry};

/// Usage of `starlings peer`.
pub const PEER_USAGE: &str = "\
Usage:
  starlings peer add NAME URL [--token-env VAR | --token-stdin] [--description TEXT]
                                Register a peer gateway (its address, or its A2A endpoint)
  starlings peer list [--json]  The registered peers
  starlings peer remove NAME    Forget a peer
  starlings peer send NAME [--context ID] [--timeout SECS] MESSAGE...
                                Send a message and print the answer (and the context
                                id that continues the conversation)

Peers are kept in peers.toml beside the configuration file, owner-only. A Starlings
peer serves A2A from `starlings gateway` with [a2a] on. See docs/PEERS.md.";

fn value(args: &[String], flag: &str) -> Option<String> {
    let at = args.iter().position(|arg| arg == flag)?;
    args.get(at + 1).cloned()
}

/// The arguments that are not flags or their values.
fn positional(args: &[String], with_value: &[&str], bare: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        if with_value.contains(&arg) {
            index += 2;
            continue;
        }
        if !bare.contains(&arg) {
            out.push(args[index].clone());
        }
        index += 1;
    }
    out
}

/// `starlings peer …`; `args` follows `peer`.
pub async fn run(args: &[String]) -> i32 {
    let path = peers::registry_path();
    let outcome = async {
        let mut registry = PeerRegistry::load(&path)?;
        match args.first().map(String::as_str) {
            Some("add") => {
                let rest = &args[1..];
                let words = positional(rest, &["--token-env", "--description"], &["--token-stdin"]);
                let [name, url] = words.as_slice() else {
                    return Err("peer add needs NAME and URL".to_string());
                };
                let token = if rest.iter().any(|arg| arg == "--token-stdin") {
                    let mut text = String::new();
                    std::io::stdin()
                        .read_to_string(&mut text)
                        .map_err(|error| error.to_string())?;
                    Some(text.trim().to_string()).filter(|token| !token.is_empty())
                } else {
                    None
                };
                let peer = Peer {
                    name: name.clone(),
                    url: url.clone(),
                    token_env: value(rest, "--token-env"),
                    token,
                    description: value(rest, "--description").unwrap_or_default(),
                };
                let reachable = peers::card(&peer, Duration::from_secs(5)).await;
                let replaced = registry.add(peer.clone())?;
                registry.save(&path)?;
                println!(
                    "{} peer {name} at {}",
                    if replaced { "updated" } else { "added" },
                    peer.endpoint()
                );
                match reachable {
                    Ok(card) => println!(
                        "it answers as \"{}\"",
                        card["name"].as_str().unwrap_or("an agent")
                    ),
                    Err(error) => {
                        println!("its agent card did not answer now ({error}); saved anyway")
                    }
                }
                Ok(())
            }
            Some("list") => {
                if args.iter().any(|arg| arg == "--json") {
                    let listed: Vec<serde_json::Value> = registry
                        .peers
                        .iter()
                        .map(|peer| {
                            serde_json::json!({
                                "name": peer.name, "url": peer.url,
                                "endpoint": peer.endpoint(),
                                "token": if peer.token_env.is_some() { "environment" }
                                    else if peer.token.is_some() { "stored" } else { "none" },
                                "description": peer.description,
                            })
                        })
                        .collect();
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&listed).unwrap_or_default()
                    );
                } else if registry.peers.is_empty() {
                    println!("no peers (starlings peer add NAME URL)");
                } else {
                    for peer in &registry.peers {
                        println!(
                            "{:<16} {}  {}",
                            peer.name,
                            peer.endpoint(),
                            peer.description
                        );
                    }
                }
                Ok(())
            }
            Some("remove") => {
                let name = args.get(1).ok_or("peer remove needs NAME")?;
                if !registry.remove(name) {
                    return Err(format!("there is no peer '{name}'"));
                }
                registry.save(&path)?;
                println!("removed peer {name}");
                Ok(())
            }
            Some("send") => {
                let rest = &args[1..];
                let words = positional(rest, &["--context", "--timeout"], &[]);
                let (name, message) = words
                    .split_first()
                    .filter(|(_, message)| !message.is_empty())
                    .ok_or("peer send needs NAME and a message")?;
                let peer = registry
                    .get(name)
                    .ok_or_else(|| format!("there is no peer '{name}' (starlings peer list)"))?;
                let timeout = value(rest, "--timeout")
                    .map(|secs| secs.parse::<u64>().map(Duration::from_secs))
                    .transpose()
                    .map_err(|_| "--timeout takes seconds".to_string())?;
                let reply = peers::send(
                    peer,
                    &message.join(" "),
                    value(rest, "--context").as_deref(),
                    timeout,
                )
                .await?;
                println!("{}", reply.text);
                if let Some(context) = reply.context_id {
                    eprintln!("(context {context}; continue with --context {context})");
                }
                Ok(())
            }
            _ => {
                println!("{PEER_USAGE}");
                Ok(())
            }
        }
    }
    .await;
    match outcome {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("starlings peer: {error}");
            1
        }
    }
}
