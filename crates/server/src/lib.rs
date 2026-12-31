//! The server edition of Cortex, first part: a program for Linux that starts
//! from its icon, at boot, or on a machine without a desktop, and is used in
//! the browser or from the terminal. Without the feature `page` it has no page
//! and no icon: that is the smaller package for machines without a desktop.
//!
//! It has sign-in, a list of signed-in devices, backups, files and the state of
//! the machine, chat with a model of the owner's choice, and an agent that
//! works on this computer (`agent`).
//!
//! Its page is served to this computer only. Other computers of the owner come
//! in over an encrypted port, once the owner let them (see `network`).

pub mod acts;
pub mod agent;
pub mod bench;
pub mod calendar;
pub mod chat;
pub mod clock;
pub mod copy;
mod daily;
pub mod desk;
pub mod files;
pub mod health;
pub mod host;
mod http1;
pub mod jobs;
pub mod landing;
pub mod machine;
pub mod mail;
mod manage;
pub mod model;
pub mod network;
pub mod notices;
pub mod packs;
pub mod people;
pub mod projects;
pub mod reading;
pub mod remote;
pub mod repo;
mod sharing;
pub mod skills;
pub mod sources;
pub mod spending;
pub mod store;
pub mod tasks;
pub mod tools;
pub mod transfer;
pub mod trash;
mod unpack;
pub mod upgrade;
pub mod web;

/// Loopback port; fixed, because the browser ties a sign-in to it.
pub const DEFAULT_PORT: u16 = 47_615;
