use ethers::{contract::{abigen}, providers::{Middleware, Provider, Ws}, types::{Address, H256, U256}};
use tokio_stream::StreamExt;
use ethers::abi::{Abi};
use std::{env, fs::File};
use std::io::BufReader;

// ... imports

abigen!(
    IUniswapV2Factory,
    "abis/uniswap_v2.json",
    event_derives(serde::Deserialize, serde::Serialize)
);

abigen!(
    IUniswapV2Pair,
    "abis/uniswap_pair.json",
    event_derives(serde::Deserialize, serde::Serialize)
);

abigen!(
    IUniswapV2Router,
    "abis/uniswap_router_abi.json",
    event_derives(serde::Deserialize, serde::Serialize)
);

fn load_abi(path: &str) -> Abi {
    let file = File::open(path).expect("ABI file not found");
    let reader = BufReader::new(file);
    serde_json::from_reader(reader).expect("Failed to parse the ABI")
}

fn get_amount_out_calculation(amount_in: U256, reserve_in: U256, reserve_out: U256) -> U256 {
    if amount_in.is_zero() || reserve_in.is_zero() || reserve_out.is_zero() {
        return U256::zero();
    }
    let amount_in_with_fee = amount_in * U256::from(997);
    let numerator = amount_in_with_fee * reserve_out;
    let denominator = reserve_in.checked_mul(U256::from(1000)).unwrap_or_default()
        .checked_add(amount_in_with_fee).unwrap_or_default();
    numerator.checked_div(denominator).unwrap_or_default()
}

async fn get_pair_address(factory: Address, token_a: Address, token_b: Address, provider: Provider<Ws>) -> Result<Address, anyhow::Error> {
    let factory = IUniswapV2Factory::new(factory, provider.into());
    let pair_address: Address = factory.get_pair(token_a, token_b).call().await?;
    Ok(pair_address)
}

async fn get_amount_out(provider: Provider<Ws>, pair_address: Address, amount_in: U256, input_token_address: Address, _output_token_address: Address) -> Result<U256, anyhow::Error> {
    let pair_contract = IUniswapV2Pair::new(pair_address, provider.into());
    let (raw_reserve0, raw_reserve1, _time) = pair_contract.get_reserves().call().await?;
    let reserve_0: U256 = U256::from(raw_reserve0);
    let reserve_1: U256 = U256::from(raw_reserve1);
    let token0: Address = pair_contract.token_0().call().await?;
    let (reserve_in, reserve_out) = if input_token_address == token0 {
        (reserve_0, reserve_1)
    } else {
        (reserve_1, reserve_0)
    };
    if reserve_in.is_zero() || reserve_out.is_zero() {
        return Err(anyhow::anyhow!("Reserves are zero"));
    }
    let amount_out = get_amount_out_calculation(amount_in, reserve_in, reserve_out);
    Ok(amount_out)
}

async fn process_pending_tx(provider: Provider<Ws>, tx_hash: H256) -> Result<(), anyhow::Error> {
    let ROUTER_ABI = load_abi("abis/uniswap_router_abi.json");
    let uni_factory_address: Address = "0x5C69bEe701ef814a2B6a3EDD4B1652CB9cc5aA6f".parse()?;
    let sushi_factory_address: Address = "0xC0AEe478e3658e2610c5F7A4A2E1777cE9e4f2Ac".parse()?;
    if let Some(tx) = provider.get_transaction(tx_hash).await? {

        let input_data = tx.input.as_ref();
        if input_data.len() < 4 {
            return Ok(());
        }

        let identifier = &input_data[0..4];

        let data = &input_data[4..];
        let addresses: [Address; 4] = match ROUTER_ABI.functions().find(|f| f.short_signature() == identifier) {
            Some(f) => {
                let mut uniswap_pair_address: Address = Address::zero();
                let mut sushiswap_pair_address: Address = Address::zero();
                let mut token_a_address: Address = Address::zero();
                let mut token_b_address: Address = Address::zero();
                if f.name == "swapExactETHForTokens" {
                    println!("found swap ETH for tokens");
                    let decoded = f.decode_input(data)?;
                    let path = decoded[1].clone().into_array().unwrap();
                    println!("path = {:?}", path);
                    token_a_address = path[0].clone().into_address().unwrap();
                    token_b_address = path[1].clone().into_address().unwrap();
                    uniswap_pair_address = get_pair_address(uni_factory_address, token_a_address, token_b_address, provider.clone()).await?;
                    sushiswap_pair_address = get_pair_address(sushi_factory_address, token_a_address, token_b_address, provider.clone()).await?;
                    println!("all addresses: 0x{:x}, 0x{:x}, 0x{:x}, 0x{:x}", token_a_address, token_b_address, uniswap_pair_address, sushiswap_pair_address);
                }
                else if f.name == "swapExactTokensForTokens" || f.name == "swapExactTokensForETH" {
                    println!("found swap tokens for tokens");
                    let decoded = f.decode_input(data)?;
                    let path = decoded[2].clone().into_array().unwrap();
                    println!("path = {:?}", path);
                    token_a_address = path[0].clone().into_address().unwrap();
                    token_b_address = path[1].clone().into_address().unwrap();
                    uniswap_pair_address = get_pair_address(uni_factory_address, token_a_address, token_b_address, provider.clone()).await?;
                    sushiswap_pair_address = get_pair_address(sushi_factory_address, token_a_address, token_b_address, provider.clone()).await?;
                    println!("all addresses: 0x{:x}, 0x{:x}, 0x{:x}, 0x{:x}", token_a_address, token_b_address, uniswap_pair_address, sushiswap_pair_address);
                }
                [token_a_address, token_b_address, uniswap_pair_address, sushiswap_pair_address]
            },
            None => {
                return Ok(());
            }
        };
        if addresses[2].is_zero() || addresses[3].is_zero() {
            return Ok(());
        }
        let amount_in: U256 = U256::from(1_000_000_000_000_000_000u64);
        let input_token_address = addresses[0];
        let output_token_address = addresses[1];
        let uniswap_pair_address = addresses[2];
        let sushiswap_pair_address = addresses[3];
        let amount_out_uniswap = get_amount_out(provider.clone(), uniswap_pair_address, amount_in, input_token_address, output_token_address).await?;
        let amount_out_sushiswap = get_amount_out(provider.clone(), sushiswap_pair_address, amount_out_uniswap, output_token_address, input_token_address).await?;
        println!("Tx: 0x{:x} | Amount In: {} | Uniswap Out: {} | Sushiswap Out: {}", tx_hash, amount_in, amount_out_uniswap, amount_out_sushiswap);
        println!("--------------------------------------------------");
        println!("difference in output: {}", amount_out_sushiswap.checked_sub(amount_in).unwrap_or(U256::zero()));
        if amount_out_sushiswap > amount_in {
            println!("ARBITRAGE OPPORTUNITY DETECTED! (Tx: 0x{:x})", tx_hash);
        }
        println!("--------------------------------------------------");
        let amount_out_sushiswap = get_amount_out(provider.clone(), sushiswap_pair_address, amount_in, input_token_address, output_token_address).await?;
        let amount_out_uniswap = get_amount_out(provider.clone(), uniswap_pair_address, amount_out_sushiswap, output_token_address, input_token_address).await?;
        println!("Tx: 0x{:x} | Amount In: {} | Uniswap Out: {} | Sushiswap Out: {}", tx_hash, amount_in, amount_out_uniswap, amount_out_sushiswap);
        println!("--------------------------------------------------");
        println!("difference in output: {}", amount_out_sushiswap.checked_sub(amount_in).unwrap_or(U256::zero()));
        if amount_out_uniswap > amount_in {
            println!("ARBITRAGE OPPORTUNITY DETECTED! (Tx: 0x{:x})", tx_hash);
        }
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), anyhow::Error> {
    dotenv::dotenv().ok();
    let wss_url = env::var("WSS_NODE_ENDPOINT").unwrap_or_default();
    println!("Connecting to WebSocket at: {}", wss_url);
    
    let ws = Ws::connect(wss_url).await?;
    let provider = Provider::new(ws);

    let mut stream = provider.subscribe_pending_txs().await?.fuse();
    
    println!("Bot started, streaming pending transactions...");
    
    while let Some(tx_hash) = stream.next().await {
        let value = provider.clone();
        tokio::spawn(async move {
            if let Err(e) = process_pending_tx(value.clone(), tx_hash).await {
                eprintln!("Error processing tx: {:?}", e);
            }
        });
    }

    Ok(())
}