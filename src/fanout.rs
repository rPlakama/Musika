// Musika — a keyboard-driven music player.
// Copyright (C) 2026 rPlakama <rPlakama@proton.me>
//
// This program is free software; you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation; either version 2 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program; if not, see <https://www.gnu.org/licenses/>.

use anyhow::Result;
use tokio::task::JoinSet;

use crate::consts::FETCH_CONCURRENCY;

/// Calls `on_result` for each id with at most [`FETCH_CONCURRENCY`] fetches in
/// flight, so callers can fold results without materialising the whole set.
///
/// The window slides (N-19): a finished fetch frees its slot for the next id
/// immediately instead of waiting for the slowest fetch of the current chunk,
/// so one slow request only delays the ids queued behind it.
pub async fn for_each_bounded<T, F, Fut, G>(ids: &[String], f: F, on_result: G)
where
    T: Send + 'static,
    F: Fn(String) -> Fut + Clone + Send + 'static,
    Fut: std::future::Future<Output = Result<T>> + Send + 'static,
    G: FnMut(String, Result<T>),
{
    for_each_windowed(ids, FETCH_CONCURRENCY, f, on_result).await;
}

/// Sliding-window concurrent fanout driver.
///
/// Keeps at most `window` fetches in flight and refills each freed slot
/// immediately before returning the completed result, so callers can fold
/// results either synchronously or asynchronously (`while let Some((id, res)) = fanout.next().await`).
pub struct BoundedFanout<'a, T, F, Fut> {
    set: JoinSet<(String, Result<T>)>,
    queued: std::slice::Iter<'a, String>,
    f: F,
    _fut: std::marker::PhantomData<fn() -> Fut>,
}

impl<'a, T, F, Fut> BoundedFanout<'a, T, F, Fut>
where
    T: Send + 'static,
    F: Fn(String) -> Fut + Clone + Send + 'static,
    Fut: std::future::Future<Output = Result<T>> + Send + 'static,
{
    pub fn new(ids: &'a [String], window: usize, f: F) -> Self {
        let window = window.max(1);
        let mut set = JoinSet::new();
        let mut queued = ids.iter();
        while set.len() < window {
            let Some(id) = queued.next() else { break };
            spawn_fetch(&mut set, id, &f);
        }
        Self {
            set,
            queued,
            f,
            _fut: std::marker::PhantomData,
        }
    }

    pub async fn next(&mut self) -> Option<(String, Result<T>)> {
        let joined = self.set.join_next().await?;
        // Refill the freed slot before returning so network I/O stays pipelined
        // while the caller processes the completed item.
        if let Some(id) = self.queued.next() {
            spawn_fetch(&mut self.set, id, &self.f);
        }
        Some(match joined {
            Ok((id, result)) => (id, result),
            Err(err) => (
                "<task>".to_string(),
                Err(anyhow::anyhow!("fetch task failed: {err}")),
            ),
        })
    }
}

/// [`for_each_bounded`] with an explicit window width.
///
/// The download passes run much heavier work per id and stay polite to the
/// server with the user-configured download window.
pub async fn for_each_windowed<T, F, Fut, G>(ids: &[String], window: usize, f: F, mut on_result: G)
where
    T: Send + 'static,
    F: Fn(String) -> Fut + Clone + Send + 'static,
    Fut: std::future::Future<Output = Result<T>> + Send + 'static,
    G: FnMut(String, Result<T>),
{
    let mut fanout = BoundedFanout::new(ids, window, f);
    while let Some((id, result)) = fanout.next().await {
        on_result(id, result);
    }
}

fn spawn_fetch<T, F, Fut>(set: &mut JoinSet<(String, Result<T>)>, id: &str, f: &F)
where
    T: Send + 'static,
    F: Fn(String) -> Fut + Clone + Send + 'static,
    Fut: std::future::Future<Output = Result<T>> + Send + 'static,
{
    let id = id.to_string();
    let f = f.clone();
    set.spawn(async move {
        let result = f(id.clone()).await;
        (id, result)
    });
}

pub async fn map_bounded<T, F, Fut>(ids: Vec<String>, f: F) -> Vec<(String, Result<T>)>
where
    T: Send + 'static,
    F: Fn(String) -> Fut + Clone + Send + 'static,
    Fut: std::future::Future<Output = Result<T>> + Send + 'static,
{
    let mut results = Vec::with_capacity(ids.len());
    for_each_bounded(&ids, f, |id, result| results.push((id, result))).await;
    results
}
