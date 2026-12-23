# Verus Carbide 0.2.0

Carbide 0.2.0 adds live updates from local daemons and makes it easier to
follow a block’s transactions, inspect notarization signatures, and trace
where payments went.

## Watch the network

- **Live updates.** In Sources (`F2`), select a local daemon and press `z`
  for ZMQ setup instructions. Carbide can decode raw blocks and transactions
  locally. It checks mempool membership over RPC to catch missed notifications.
  ZMQ is optional. Existing RPC polling still works.
- **Linked dashboard.** Select a block to highlight its confirmed transactions,
  or select a transaction to bring its block into view. Blue tiles marked
  `◆` show the connection. Press `Tab` to switch panes.
- **Mining payouts.** Open Charts (`F9`) and press `6` to compare PoW block
  counts and shares. Press `Tab` for the table or `p` to inspect the payout
  addresses used to infer pool names. PoW block details also show the
  VerusHash version when identifiable.
- **Banned peers.** Press `b` in the peer list to see bans and expiration
  times. The map uses local GeoIP data and marks subnet locations as approximate.

## Investigate chain activity

- **Notarizations.** Press `F4` on a pending or confirmed notarization to
  inspect available witness evidence, signing heights, and confirming or
  rejecting signatures. Open a signer’s identity on the signing chain.
- **Identities.** Carbide distinguishes registrations, imports, and updates
  for each identity output. Oracle updates appear on identity, transaction,
  and block summaries. A Content Multimap badge counts populated keys.
- **Marketplace.** Press `Shift-O` on an identity with open offers to browse
  its sell and buy offers. For past trades, follow transaction links from
  funding through the signed offer to settlement or refund.
- **DeFi.** Use `F8` to trace supported launch funding and import reward
  payouts. The trail separates verified payments from unattributed fees.

## Everyday improvements

Cached transactions open more reliably offline. Search and bookmark fields
support editing in place, and long lists respond more promptly when you
release a navigation key. Charts have clearer labels and a more readable
PoW Ratio scale.

There’s also a new Easter egg.
