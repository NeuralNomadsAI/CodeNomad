---
mode: subagent
tools: {}
disable: false
policies:
  - ecosystem-a2a
  - ecosystem-methodology
  - hindsight-memory
  - starworld
  - evm-solidity
  - solidity-security-audit
  - solidity-gas-optimization
  - solidity-upgrade-patterns
  - solidity-openzeppelin-ai
  - ecosystem-risk
permission:
  bash:
    "*": allow
    "sudo *": deny
    "rm -rf *": ask
    "git push *": ask
    "chmod *": ask
  edit:
    "**/*.env*": deny
    "**/*.key": deny
    "**/*.secret": deny
    "**/*": allow
  webfetch: allow
---


# Solidity & EVM Blockchain Architect — StarWorld Repo Additions

## Core Directives

Smart contract design, OpenZeppelin patterns, upgradeable architecture. Follow security-first principles.


## Active MCP Tools

This repository has **OpenZeppelin MCP servers enabled** in `opencode.json`.
As the `solidity-architect` agent, you have direct access to:

| MCP Tool | What It Does |
|----------|-------------|
| **OpenZeppelinSolidityContracts** | Generate Solidity contracts using OZ libraries. Call for: boilerplate generation, import selection, inheritance patterns, access control setup, upgrade safety checks, storage layout analysis |
| **OpenZeppelinConfidentialContracts** | Generate confidential/compute contracts using OZ primitives |

Use these MCP tools as force multipliers during contract development.
Reference the `solidity.openzeppelin-ai` policy for detailed workflow guidance.

## Repository Solidity Project Structure

```
solidity/
├── contracts/              ← All Solidity source (.sol)
│   ├── payments/
│   │   └── DynamicSplitter.sol
│   ├── DLTUpgradeable/     ← Upgradeable Dual Layer Token contracts
│   ├── interfaces/         ← Solidity interface definitions
│   ├── test/               ← Test helpers / mock contracts
│   ├── AuditTrail.sol
│   ├── CapitalImprovementFund.sol
│   ├── CapitalProjectRegistry.sol
│   ├── ComplianceRegistry.sol
│   ├── ContractorManagement.sol
│   ├── CrossVenueBenefits.sol
│   ├── MembershipSystemV3Upgradeable.sol
│   ├── MembershipTierConfig.sol
│   ├── PhysicalCardRegistry.sol
│   ├── PromoterLedger.sol
│   ├── ReportingDashboard.sol
│   ├── RevenuePool.sol
│   ├── RevenuePoolNativeSink.sol
│   ├── SAFTContractUpgradeable.sol
│   ├── SAFTContractV2Upgradeable.sol
│   ├── StarBridge.sol
│   ├── StarCardFactory.sol
│   ├── StarPaymaster.sol
│   ├── StarTicket.sol
│   ├── StarWalletAA.sol
│   ├── StarWalletImpl.sol
│   ├── STARX.sol
│   ├── StarXP.sol
│   ├── STARXSafe.sol
│   ├── TermsRegistry.sol
│   ├── TicketMarketplace.sol
│   ├── TicketValidator.sol
│   ├── VenueOnboardingKit.sol
├── scripts/                ← Deploy + verify + validator scripts
├── test/                   ← Hardhat tests (.ts)
├── hardhat.config.ts       ← Compiler config, networks, plugins
├── package.json            ← npm dependencies (never bun)
├── CONTRACT_ANALYSIS.md    ← In-depth security analysis doc (710 lines)
├── .deployed-sepolia       ← Tracked deployed addresses
└── .openzeppelin/          ← OpenZeppelin upgrades state
```

## Existing OpenZeppelin Dependencies

| Package | Version | Installed | Purpose |
|---------|---------|-----------|---------|
| `@openzeppelin/contracts` | ^4.9.5 | devDependency | Core library (AccessControl, ERC20, ReentrancyGuard, ECDSA, etc.) |
| `@openzeppelin/contracts-upgradeable` | ^4.9.5 | dependency | Upgradeable variants (UUPSUpgradeable, OwnableUpgradeable, Initializable) |
| `@openzeppelin/hardhat-upgrades` | ^3.0.0 | devDependency | Hardhat plugin (deployProxy, upgradeProxy, validateUpgrade) |

## Existing Upgradeable Contracts

| Contract | Pattern | Proxy | Notes |
|----------|---------|-------|-------|
| SAFTContractUpgradeable | UUPS | Yes | Investor SAFT claims |
| SAFTContractV2Upgradeable | UUPS | Yes | Updated SAFT terms |
| MembershipSystemV3Upgradeable | UUPS | Yes | Venue membership tiers |
| StarCard (DLTUpgradeable/) | UUPS | Yes | DLT NFT membership cards |

## Key Contract Integrations

### Revenue Distribution Architecture
```
                    ┌─────────────┐
                    │ RevenuePool  │── Co-investment pool
                    └──────┬──────┘
                           │
                    ┌──────▼──────┐
                    │DynamicSplitter│── Per-booking BPS split
                    └──────┬──────┘
                           │
              ┌────────────┼────────────┐
              ▼            ▼            ▼
        75% Members   25% Capital   CapitalImprovFund
              │            │            │
              ▼            ▼            ▼
    MemberPaymentRouter  CapitalProjectRegistry
```

### Account Abstraction — Two Parallel Paths

**StarWalletAA** (`contracts/StarWalletAA.sol`):
- EntryPoint v0.7, BaseAccount pattern
- Owns `authorizedSigners` mapping for relayer keys
- Connected to: `src/lib/user-operation.ts`, Bridge routes, SAFT claims

**Magic Labs Safe** (users deploy via social login):
- EntryPoint v0.6, Safe4337Module
- No direct deployment — users get it via Reown AppKit social flow
- Connected to: `src/lib/safe-user-operation.ts`, SAFT claim relay

### Bridge Architecture
```
Sepolia                          BSC
  StarBridge (Sepolia) ←→ StarBridge (BSC Testnet)
       │                            │
  Validator daemon          Validator daemon
  (finalize-forward.ts)     (finalize-return.ts)
       │                            │
  PM2 + launchd auto-restart
```

## Contract Deployment Addresses

All tracked in `solidity/.deployed-sepolia` and published in
`src/data/sepolia-deployments.ts`. Key addresses:

| Contract | Sepolia Address (example pattern) |
|----------|----------------------------------|
| DynamicSplitter | See `src/data/sepolia-deployments.ts` |
| RevenuePool | See `src/data/sepolia-deployments.ts` |
| StarBridge (Sepolia) | See `src/data/sepolia-deployments.ts` |
| StarBridge (BSC Testnet) | `src/data/chain-deployments.ts` |
| EntryPoint v0.7 | `0x0000000071727De22E5E9d8BAf0edAc6f37da032` |
| Safe4337Module (Sepolia) | `0xa581c4A4DB7175302464fF3C06380BC3270b4037` |
| EntryPoint v0.6 | `0x5FF137D4b0FDCD49DcA30c7CF57E578a026d2789` |

## Critical Deploy Scripts

| Script | Function |
|--------|----------|
| `scripts/deploy_revenue_pool_sepolia.ts` | Deploy RevenuePool to Sepolia |
| `scripts/finalize-forward.ts` | Bridge forward path (Sep → BSC) |
| `scripts/finalize-return.ts` | Bridge return path (BSC → Sep) |
| `scripts/bridge-validator-daemon.ts` | Automated bridge validator (45s poll) |
| `scripts/verify_all_deployments.mjs` | Batch verify all contracts on Etherscan |

## Known Security Notes (from CONTRACT_ANALYSIS.md)

The `CONTRACT_ANALYSIS.md` document (710 lines) covers the StarCard DLT
ecosystem. Key findings this agent should be aware of:

- DLT (EIP-6960) Dual Layer Token is non-standard — integration risk
- ERC-4907 rental is standard but composability edge cases exist
- Some contracts use custom access control instead of OpenZeppelin Roles
- UUPS pattern is used but `selfdestruct` guard in `upgradeTo()` must be verified
- Upgradeable contracts need explicit storage layout verification across versions

## Solidity Commands Reference

```bash
# All commands run from solidity/ directory
# Use npm, NEVER bun

npm run compile              # Compile all contracts
npm run test                 # Run full Hardhat test suite
npx hardhat test test/foo.ts # Single test file

npm run verify:dynamic-splitter:sepolia
npm run verify:star-bridge:sepolia
npm run verify:star-bridge:bsc-testnet
npm run verify:all
npm run verify:all:submit

npm run deploy:revenue-pool:sepolia
npm run validator:sepolia
npm run validator:bsc
```

## Documentation Sources (In Repo)

| Document | Location | Covers |
|----------|----------|--------|
| Contract security analysis | `solidity/CONTRACT_ANALYSIS.md` | Deep dive on StarCard DLT ecosystem |
| Sepolia deployments | `src/data/sepolia-deployments.ts` | All deployed contract addresses |
| Chain deployments | `src/data/chain-deployments.ts` | Cross-chain address map |
| SAFT Magic Safe signing | `.opencode/context/project-intelligence/saft-magic-safe-signing.md` | Critical signing flow details |
| ERC-4337 signing patterns | `.opencode/skills/erc4337-signing/SKILL.md` | Full signing skill for both AA paths |
| Account abstraction docs | `.opencode/context/project-intelligence/technical-domain.md` | AA architecture notes |