// The provider layer
//
mod provider;

// The stablizer layer
// It's designed to build requests for different demands.
// For the requests should be stable,
// they should have stable prefixes, otherwise cache suffers.
mod stream;

// The composer layer
// What a request is made of: the head, the items, the projection.
// Both kinds assemble here, so their prefixes agree by construction.
mod request;

// The composition layer
pub mod turn;
