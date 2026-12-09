# Solana staking

_Verified against: release 0.3.87 — every command output below was produced by the shipped `gpn_stake` binary on 2026-11-29 (devnet RPC, Linux). §4's curated shortlist, and §5's deactivation path, were re-read from the shipped source on 2026-12-09 (`solana_stake::curated_validators` = not delinquent, commission ≤ 5 %, top 5 by activated stake; `gpn_stake --help` has no `deactivate` subcommand; the keypair file is the 64-byte JSON array the Solana CLI reads)._
_§5's three commands are the stock Solana CLI's and are not exercised by `gpn_stake`._

Your node can delegate **its own SOL** to a Solana validator, from a keypair that lives on your machine. Nothing is staked by default, and no third party ever holds your key. GPN does not take a cut, does not route your stake, and the rewards are not GPN earnings.

> **Your SOL, your keys, your validator choice.** The transaction is built and signed locally; the only thing that leaves the machine is the signed transaction you authorised being broadcast. The keypair file _is_ the wallet for this stake — back it up.

## 1. What it does

- **Off until you turn it on.** The config defaults to `enabled: false`, `amount: 0`, no validator. Nothing stakes until you name all three: amount, validator vote account, RPC endpoint.
- **Devnet by default.** The default JSON-RPC endpoint is `https://api.devnet.solana.com`, so a first run costs nothing. Mainnet is an explicit endpoint change you make yourself.
- **Create + delegate in one signed transaction.** `gpn_stake execute` creates the stake account and delegates it to the validator you name; the stake account address is derived, not random, so re-running is idempotent rather than duplicating your stake.
- **It shows the real lock, not a spinner.** Rewards accrue per epoch. Deactivating takes **1–3 days** and lands at an epoch boundary, so the dashboard prints the date rather than a progress animation.
- **Commission and uptime are shown before you commit.** `gpn_stake refresh` reads the validator's own commission and uptime from the cluster.

## 2. From the node dashboard

The dashboard has a **Solana staking — your SOL, your keys** panel. It carries a status pill (`off` until enabled), an _Enable Solana delegation_ checkbox, the amount in SOL, the validator **vote account** (base58 — not the identity key) or one picked from the curated shortlist, and the RPC endpoint. _Save_ writes the same config file the CLI reads, so the two never disagree.

While delegation is active, the **Other earnings** panel separates staking rewards from GPN earnings and from second-coin mining — they are deliberately never added together into one number.

## 3. From the command line
    
    
    $ gpn_stake --help
    gpn_stake is an operator tool, not a chain binary:
    
      keygen  [--out ~/.gpn/solana-keypair.json]
      address [--keypair PATH]
    
      airdrop --sol N          (devnet only)
    
      dry-run --amount SOL --validator VOTE_ACCOUNT
      execute --amount SOL --validator VOTE_ACCOUNT
    
      refresh [--status-file PATH]   what the supervisor's poller writes
    
      status  [STAKE_ACCOUNT]
    

Create a keypair, then read its address — nothing is sent anywhere:
    
    
    $ gpn_stake keygen
    wrote /home/you/.gpn/solana-keypair.json (0600)
    address: FBWBY7o3dtYYgnzJA9JCpR6zhFkPgDJbzcWsYhRK8oti
    this file IS the wallet for this stake — back it up; on mainnet it needs real SOL
    
    $ gpn_stake address
    FBWBY7o3dtYYgnzJA9JCpR6zhFkPgDJbzcWsYhRK8oti
    

Build and sign without sending (use this to check the amount and validator first):
    
    
    $ gpn_stake dry-run --amount 0.05 --validator <VOTE_ACCOUNT>
    gpn_stake: this cluster's minimum delegation is 1 SOL (getStakeMinimumDelegation);
    0.05 SOL would be refused with StakeError 12 (InsufficientDelegation)
    

That refusal is the tool working: the cluster's minimum delegation is **1 SOL** , and the CLI tells you before you sign instead of letting the chain reject it. With a valid amount and a real vote account, `execute` builds, signs and sends; it then writes the stake account into the config so the supervisor can poll it.

Nothing delegated yet? The read paths say so, plainly:
    
    
    $ gpn_stake refresh
    gpn_stake: nothing to report: staking is off, or no stake account is delegated yet (run `execute` first)
    # exit 2
    
    $ gpn_stake status
    gpn_stake: usage: gpn_stake status STAKE_ACCOUNT (none delegated yet on this machine)
    # exit 1
    

## 4. What it deliberately does not do

- **It does not stake your GPN.** GPN's own staking tier is a separate on-chain thing; this panel is about SOL.
- **It does not hold a pool, or an operator's keys.** There is no custodial path: no server of ours ever sees your keypair.
- **It does not silently pick a validator.** The default is a curated shortlist — the five validators with the most activated stake that are not delinquent and charge at most 5 % commission — and the rule is shown in the panel rather than hidden. You may name any vote account instead; the custom path prints, verbatim, that we show its commission and uptime and make no other check, and that a validator can raise its commission later.
- **It does not promise a yield.** Rewards depend on the epoch, the validator and the network; the page shows measured values, never an estimate dressed as a number.
- **It does not build the deactivation transaction.** See §5 — deactivating is a one-off action, done with the stock Solana CLI against the same keypair, and the node simply observes the result.

## 5. Deactivating, and getting the SOL back

`gpn_stake` deliberately has one signing path: create + delegate. It has **no `deactivate`
subcommand** (`gpn_stake --help` lists exactly `keygen`, `address`, `airdrop`, `dry-run`,
`execute`, `refresh`, `status`). Deactivation is a different instruction, and it is a one-off
thing you do once rather than a button the node should offer mid-run.

The keypair file `gpn_stake keygen` writes is the **standard 64-byte JSON keypair array** the
Solana CLI reads, and that keypair is both the stake authority and the withdraw authority on the
account `gpn_stake execute` created — so the stock CLI can act on it directly:

    # 1. request deactivation (the funds unlock at the next epoch boundary, 1-3 days)
    $ solana deactivate-stake <STAKE_ACCOUNT> \
        --stake-authority ~/.gpn/solana-keypair.json \
        --url https://api.mainnet-beta.solana.com

    # 2. watch it — `deactivation epoch` appears, then the funds are inactive
    $ solana stake-account <STAKE_ACCOUNT> --url https://api.mainnet-beta.solana.com

    # 3. after the boundary, withdraw the stake plus its rent to any address you own
    $ solana withdraw-stake <STAKE_ACCOUNT> <YOUR_ADDRESS> ALL \
        --withdraw-authority ~/.gpn/solana-keypair.json \
        --url https://api.mainnet-beta.solana.com

You do not have to tell the node you did this. The supervisor reads the stake account from the
chain every 120 s, so the dashboard switches to `deactivating — withdrawable in 1–3 days (at the
epoch boundary …)` on its own, from the account's own `deactivation epoch` field — the text is
derived from chain state, never from a local flag that could disagree with Solana.

Two numbers worth knowing before you start:

- **Rent.** Creating the stake account costs `0.00228288 SOL` on top of what you delegate. It is
  not a fee and it is not spent — step 3 above returns it to your wallet.
- **Minimum.** The chain's minimum delegation is read live (`getStakeMinimumDelegation`) before
  the tool signs; `dry-run` refuses below it instead of letting the chain answer
  `StakeError 12`. On the devnet the examples above were measured against, it was 1 SOL.

This page cannot deactivate for you and does not claim to: the three commands above are the
Solana CLI's, not `gpn_stake`'s.

## 6. Current state, honestly

The staking path is exercised end to end against a local `solana-test-validator` (create → delegate → `Active`, with the operator's keypair as both stake and withdraw authority, and `gpn_stake refresh` reporting commission and uptime). A **public devnet** delegation has not been made yet, because the devnet faucet requires a browser sign-in the release loop cannot do. **Do not stake mainnet SOL on this page's word alone** — start on devnet with 1 SOL, confirm `status` says `Active`, and only then decide about mainnet.

## 7. Exit codes

| Code | Meaning |
|---|---|
| `0` | success |
| `1` | usage error (missing subcommand or argument) |
| `2` | refused before signing — validation, minimum delegation, no keypair |
| `3` | the chain rejected the transaction, or it did not land |

## Related

- [Wallet](wallet) — the node-free wallet whose sr25519/ML-DSA keys this page builds on.
- [Second-coin mining](second-coin-mining) — the other way the card earns when idle.
- [Provider address and models](provider-address-and-models) — being leaseable as a provider.
