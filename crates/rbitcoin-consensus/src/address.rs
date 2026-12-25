//! Addresses of this chain. They are Bitcoin's, except that segwit ones have
//! their own prefix, so nobody mistakes one chain for the other. rust-bitcoin
//! only knows Bitcoin's prefixes: never show its `Address` to anyone.

use bitcoin::address::{Address, NetworkUnchecked};
use bitcoin::bech32::{segwit, Fe32, Hrp};
use bitcoin::{Network, Script, ScriptBuf, WitnessProgram, WitnessVersion};

/// What segwit addresses start with, before the `1`.
fn prefix(network: Network) -> Hrp {
    match network {
        Network::Bitcoin => Hrp::parse_unchecked("bs"),
        _ => Hrp::parse_unchecked("bsrt"),
    }
}

/// The address that pays to a script, if there is one.
pub fn encode(script: &Script, network: Network) -> Option<String> {
    let address = Address::from_script(script, network).ok()?;
    let Some(program) = address.witness_program() else {
        return Some(address.to_string());
    };
    let version = Fe32::try_from(program.version().to_num()).ok()?;
    segwit::encode(prefix(network), version, program.program().as_bytes()).ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddressError {
    Invalid,
    /// It is an address of another network.
    WrongNetwork,
}

/// The script that an address pays to.
pub fn decode(address: &str, network: Network) -> Result<ScriptBuf, AddressError> {
    if let Ok((hrp, version, program)) = segwit::decode(address) {
        let version =
            WitnessVersion::try_from(version.to_u8()).map_err(|_| AddressError::Invalid)?;
        let program = WitnessProgram::new(version, &program).map_err(|_| AddressError::Invalid)?;
        if hrp != prefix(network) {
            return Err(AddressError::WrongNetwork);
        }
        return Ok(ScriptBuf::new_witness_program(&program));
    }
    let address: Address<NetworkUnchecked> = address.parse().map_err(|_| AddressError::Invalid)?;
    address
        .require_network(network)
        .map(|address| address.script_pubkey())
        .map_err(|_| AddressError::WrongNetwork)
}
