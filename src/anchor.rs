//! Helpers for building Anchor instructions.

use borsh::BorshSerialize;
use sha2::{Digest, Sha256};
use solana_instruction::{AccountMeta, Instruction};
use solana_pubkey::Pubkey;

/// Returns the first eight bytes of the SHA-256 hash of `global:<ix_name>`.
pub fn discriminator(ix_name: &str) -> [u8; 8] {
    let mut hash = Sha256::new();
    hash.update(b"global:");
    hash.update(ix_name.as_bytes());
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&hash.finalize()[..8]);
    bytes
}

/// Builds an instruction with the discriminator followed by Borsh-encoded arguments.
///
/// # Panics
///
/// Panics if serialization fails, including when a custom [`BorshSerialize`]
/// implementation returns an error.
pub fn instruction<A: BorshSerialize>(
    program_id: Pubkey,
    ix_name: &str,
    args: &A,
    accounts: Vec<AccountMeta>,
) -> Instruction {
    let mut data = discriminator(ix_name).to_vec();
    args.serialize(&mut data)
        .expect("failed to serialize Anchor instruction arguments");
    Instruction {
        program_id,
        accounts,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_encodes_arguments_and_preserves_accounts() {
        let program_id = Pubkey::new_from_array([1; 32]);
        let accounts = vec![
            AccountMeta::new(Pubkey::new_from_array([2; 32]), true),
            AccountMeta::new_readonly(Pubkey::new_from_array([3; 32]), false),
        ];
        let ix = instruction(program_id, "initialize", &42u64, accounts.clone());

        assert_eq!(ix.program_id, program_id);
        assert_eq!(ix.accounts, accounts);
        assert_eq!(
            ix.data,
            [0xaf, 0xaf, 0x6d, 0x1f, 0x0d, 0x98, 0x9b, 0xed, 0x2a, 0, 0, 0, 0, 0, 0, 0,]
        );
    }

    #[test]
    fn unit_arguments_leave_only_the_discriminator() {
        let ix = instruction(Pubkey::default(), "initialize", &(), vec![]);
        assert_eq!(ix.data, [0xaf, 0xaf, 0x6d, 0x1f, 0x0d, 0x98, 0x9b, 0xed]);
    }
}
