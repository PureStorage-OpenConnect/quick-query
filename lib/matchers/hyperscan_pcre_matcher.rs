// Copyright 2026 Everpure
// SPDX-License-Identifier: Apache-2.0

//! Hyperscan PCRE matcher module

mod hyperscan_helper;
mod pcre_pattern_matcher;
#[cfg(test)]
mod tests;

use anyhow::{bail, Context, Result};
use dashmap::{DashMap, DashSet};
// Metrics ecosystem is not yet 1.0, so it may not be fully stable.
// it could be replaced with OTEL if needed (but OTEL is alpha)
use metrics::{counter, describe_counter, describe_gauge, gauge};
pub use pcre_pattern_matcher::PCREPatternMatcher;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc,
    },
};
use tokio::sync::mpsc;
use tracing::*;
use tub::Pool;

use crate::{
    CaptureGroupDatatype, CapturedGroupValues, ContiguousLinesChunk, GenericMatcherMessage,
    GenericWriterMessage, MatchPatternCaptureGroups, MatchPatternMoniker, MatchPatternSetMoniker,
    MatchWithPatternSets,
};

/// A map of capture group names to their respective data types
/// for a pattern
pub type CaptureGroupNameDatatypeMap = HashMap<String, CaptureGroupDatatype>;

pub type DirectoryPath = String;

pub type SerdeFilenameSeed = String;

/// choose whether or not to serialize or deserialize hyperscan databases
pub enum HyperscanDBSerde {
    /// serialize or deserialize hyperscan databases to directory path
    Enabled(DirectoryPath, SerdeFilenameSeed),
    Disabled,
}

/// The ID of a pattern is a unique identifier determined by the system.
type MatchPatternID = usize;

/// Hyperscan PCRE matcher
///
/// ## Usage & behaviour
/// When accepting `GenericMatcherMessage`s, we just process the data `lines_chunk` immediately,
/// without buffering. It is generally recommended to send in a chunk that consists of
/// lines whose combined length is around 128KiB\*. You can achieve this by using some kind of
/// buffering mechanism _before_ sending data to the matcher. (`BufferedInputInputTransformer`
/// is one such input transformer).
///
/// \*The 128KiB limit is well tested. We have had bad experience with 4MiB and less than 64KiB.
pub struct HyperscanPCREMatcher {
    /// gives us the ID (in the corresponding HSDB), for a given pattern
    /// within a pattern set
    pattern_ids: DashMap<MatchPatternSetMoniker, HashMap<MatchPatternMoniker, MatchPatternID>>,
    /// the order of patterns in the pattern set is the same as
    /// the order of patterns in the hyperscan database. To get the id of
    /// a pattern from its moniker, we use `pattern_ids`
    pattern_monikers: DashMap<MatchPatternSetMoniker, Vec<MatchPatternMoniker>>,
    /// the order of pattern matchers in the pattern set is the same as
    /// the order of patterns in the hyperscan database. To get the id of
    /// a pattern from its moniker, we use `pattern_ids`
    pcre_pattern_matchers: DashMap<MatchPatternSetMoniker, Vec<PCREPatternMatcher>>,
    match_pattern_schemas: DashMap<
        MatchPatternSetMoniker,
        Arc<HashMap<MatchPatternMoniker, MatchPatternCaptureGroups>>,
    >,
    /// default pattern sets to match input data with
    default_match_with_pattern_sets: Vec<MatchPatternSetMoniker>,
    hyperscan_databases: DashMap<MatchPatternSetMoniker, hyperscan::prelude::BlockDatabase>,
    /// the maximum number of match tasks that will be running in parallel across all
    /// pattern sets
    ///
    /// this number is used to "pre-allocate" the hyperscan scratch spaces regardless
    /// of whether the tasks that will use these scratch spaces willever be spawned.
    max_concurrent_match_tasks: u8,
}

impl HyperscanPCREMatcher {
    pub fn new(max_concurrent_match_tasks: u8) -> Self {
        Self {
            pattern_ids: DashMap::new(),
            pattern_monikers: DashMap::new(),
            pcre_pattern_matchers: DashMap::new(),
            match_pattern_schemas: DashMap::new(),
            default_match_with_pattern_sets: vec![],
            hyperscan_databases: DashMap::new(),
            max_concurrent_match_tasks,
        }
    }

    /// pattern sets along with the patterns inside each pattern set
    pub fn patterns(&self) -> &DashMap<MatchPatternSetMoniker, Vec<MatchPatternMoniker>> {
        &self.pattern_monikers
    }

    fn insert_pattern_set(
        &self,
        pattern_set_name: MatchPatternSetMoniker,
        pcre_pattern_matchers: BTreeMap<MatchPatternMoniker, PCREPatternMatcher>,
        hyperscan_db: hyperscan::prelude::BlockDatabase,
    ) {
        self.hyperscan_databases
            .insert(pattern_set_name.clone(), hyperscan_db);
        self.match_pattern_schemas.insert(
            pattern_set_name.clone(),
            Arc::new(
                pcre_pattern_matchers
                    .iter()
                    .map(|(moniker, matcher)| {
                        (
                            moniker.clone(),
                            matcher.match_pattern_capture_groups.clone(),
                        )
                    })
                    .collect(),
            ),
        );
        self.pattern_monikers.insert(
            pattern_set_name.clone(),
            pcre_pattern_matchers.keys().cloned().collect(),
        );
        self.pcre_pattern_matchers.insert(
            pattern_set_name.clone(),
            pcre_pattern_matchers.values().cloned().collect(),
        );
        self.pattern_ids.insert(
            pattern_set_name,
            pcre_pattern_matchers
                .keys()
                .enumerate()
                .map(|(id, moniker)| (moniker.clone(), id))
                .collect(),
        );
        info!(
            num_patterns = pcre_pattern_matchers.len(),
            "inserted pattern set with patterns into matcher"
        );
    }

    /// Insert a pattern set into the matcher. The patterns in the pattern set
    /// have to be compiled and initialized using the [`PCREPatternMatcher`]
    ///
    /// we take in [`PCREPatternMatcher`]s, as a [`BTreeMap`] as we want to maintain order
    /// of the patterns in the pattern set (without having to sort them again)
    pub async fn add_pattern_set(
        &self,
        pattern_set_name: MatchPatternSetMoniker,
        mut pcre_pattern_matchers: BTreeMap<MatchPatternMoniker, PCREPatternMatcher>,
        deserialize_hyperscan_db_from_file: HyperscanDBSerde,
        serialize_hyperscan_db_to_file: HyperscanDBSerde,
    ) -> Result<()> {
        if let HyperscanDBSerde::Enabled(hyperscan_db_dir, seed) =
            deserialize_hyperscan_db_from_file
        {
            let crc32checksum = crc32_checksum_for_patterns(&pcre_pattern_matchers, &seed);
            if let Ok(hyperscan_db) = hyperscan_helper::deserialize_hsdb_from_file(
                &hyperscan_db_dir,
                &format!("cdp-hs-{}", crc32checksum),
            )
            .await
            {
                info!(
                    hyperscan_db_filepath =
                        format!("{}/cdp-hs-{}", hyperscan_db_dir, crc32checksum),
                    pattern_set_checksum = crc32checksum,
                    "hyperscan database for pattern set deserialized from file",
                );
                self.insert_pattern_set(pattern_set_name, pcre_pattern_matchers, hyperscan_db);
                return Ok(());
            }
        }

        info!("compiling hyperscan database for pattern set");
        if let Ok(hyperscan_db) =
            hyperscan_helper::build_hyperscan_database(&mut pcre_pattern_matchers)
        {
            info!("success building hyperscan database for pattern set");
            if let HyperscanDBSerde::Enabled(hyperscan_db_dir, seed) =
                serialize_hyperscan_db_to_file
            {
                // we recalculate the checksum here, as we remove patterns that fail to compile
                // while building the hyperscan database
                let crc32checksum = crc32_checksum_for_patterns(&pcre_pattern_matchers, &seed);
                if let Ok(_) = hyperscan_helper::serialize_hsdb_to_file(
                    &hyperscan_db,
                    &hyperscan_db_dir,
                    &format!("cdp-hs-{}", crc32checksum),
                )
                .await
                {
                    info!(
                        hyperscan_db_filepath =
                            format!("{}/cdp-hs-{}", hyperscan_db_dir, crc32checksum),
                        pattern_set_checksum = crc32checksum,
                        "hyperscan database for pattern set serialized to file",
                    );
                }
            }
            self.insert_pattern_set(pattern_set_name, pcre_pattern_matchers, hyperscan_db);

            // Why we're running malloc_trim here:
            //
            // - When we build and serialize HSDB, a lot of memory is required from the system, which we take.
            // - But, after the process is done, even though the memory is freed by hyperscan (there is no
            //   memory leak), the memory is still as per RSS in `ps` and `top`.
            //
            // - When memory is freed using `free()`, malloc seems to use `madvise` syscall with `MADV_FREE`,
            // which tells the OS to reuse the memory, but in a way that doesn't reflect the freed memory in
            // `ps` or `top`.
            // - Calling `malloc_trim(0)` shows the memory as freed in `ps`, since `malloc_trim` calls
            // `madvise` with `MADV_DONTNEED`.
            // - Apparently, `MADV_FREE` is faster, but trigger other issues like not reporting actual memory
            // usage to `top` (https://github.com/golang/go/issues/42330)
            // - you can refer https://stackoverflow.com/questions/15529643/what-does-malloc-trim0-really-mean
            //
            // - If this function is called multiple times (creation of multiple DBs), there may be a slight
            //   performance impact (since memory will have to be allocated again), but measuements show it's
            //   negligible.
            unsafe { libc::malloc_trim(0) };

            return Ok(());
        } else {
            bail!("error(s) encountered while processing pattern set");
        }
    }

    /// set the default pattern sets to match input data with
    pub fn set_default_match_with_pattern_sets(
        &mut self,
        default_match_with_pattern_sets: Vec<String>,
    ) {
        self.default_match_with_pattern_sets = default_match_with_pattern_sets;
    }

    pub async fn match_and_write(
        &self,
        message_receiver: mpsc::Receiver<GenericMatcherMessage>,
        patterns_set_writers_vecs: &HashMap<String, Vec<mpsc::Sender<GenericWriterMessage>>>,
    ) {
        // This is a defer statement to ensure we check if matcher has processed all input data
        let mut message_receiver = scopeguard::guard(message_receiver, |message_receiver| {
            if !message_receiver.is_empty() {
                error!("matcher service terminated without processing all input data");
            }
        });

        let total_lines_ingested = &AtomicUsize::new(0);
        let total_bytes_ingested = &AtomicU64::new(0);
        let total_unique_lines_matched = &AtomicU64::new(0);
        let total_captured_values_len = &AtomicU64::new(0);

        describe_counter!(
            "qq.lines_processed",
            "Number of lines processed by the matcher"
        );
        let lines_processed_counter = &counter!("qq.lines_processed");

        describe_counter!(
            "qq.unique_lines_matched",
            "Number of lines that matched at least one pattern across selected pattern sets"
        );
        let unique_lines_matched_counter = &counter!("qq.unique_lines_matched");

        describe_gauge!(
            "qq.unique_lines_matched_percent",
            "Percentage of lines that matched at least one pattern across selected pattern sets"
        );
        let unique_lines_matched_percentage_gauge = &gauge!("qq.unique_lines_matched_percent");

        describe_counter!("qq.bytes_input", "total number of bytes sent into matcher");
        let total_bytes_input_counter = &counter!("qq.bytes_input");

        describe_counter!(
            "qq.bytes_output",
            "total number of bytes (captured sub-strings) sent out of the matcher"
        );
        let total_bytes_output_counter = &counter!("qq.bytes_output");

        describe_gauge!(
            "qq.io_ratio_percent",
            "Ratio of input data processed to output data catured by regexes across selected pattern sets"
        );
        let io_ratio_percentage_gauge = &gauge!("qq.io_ratio_percent");

        // This is the list of "log pattern set missing error messages" that have already been logged
        // (this is to ensure we don't log the same error multiple times)
        let log_pattern_set_missing_error_messages = &DashSet::<String>::new();

        let hs_scratch_space_pools = &{
            let mut hs_scratch_space_pools = HashMap::new();
            // create multiple scratch spaces for each hsdb, so that they can be used from multiple threads

            for kv_pair in self.hyperscan_databases.iter() {
                let (pattern_set, hyperscan_db) = kv_pair.pair();
                let hs_scratches = (0..self.max_concurrent_match_tasks)
                    .map(|_| {
                        // PANICing is not an issue, as we have our panic handler,
                        // which will ensure shutdown
                        hyperscan_db
                            .alloc_scratch()
                            .context("failed to allocate hyperscan scratch")
                            .unwrap()
                    })
                    .collect();
                let pool = Pool::from_vec(hs_scratches);
                hs_scratch_space_pools.insert(pattern_set.clone(), pool);
            }
            hs_scratch_space_pools
        };

        let match_task_func = |lines_chunk: ContiguousLinesChunk,
                               match_with_pattern_sets: Arc<MatchWithPatternSets>,
                               metadata_origin: Arc<String>,
                               task_token| async move {
            // task_token releases the token when dropped (at the end of scope i.e. this function)
            let _task_token = task_token;

            let line_limits = lines_chunk.line_limits();
            let lines = lines_chunk.lines_ref();
            let data_buffer = &lines_chunk.lines_buffer().0;
            total_bytes_ingested.fetch_add(data_buffer.len() as u64, Ordering::Relaxed);
            total_lines_ingested.fetch_add(lines.len(), Ordering::Relaxed);

            let match_pattern_sets_iter = match match_with_pattern_sets.as_ref() {
                MatchWithPatternSets::Default => self.default_match_with_pattern_sets.iter(),
                MatchWithPatternSets::Single(match_pattern_set) => {
                    std::slice::from_ref(match_pattern_set).iter()
                }
                MatchWithPatternSets::Multiple(match_pattern_sets) => match_pattern_sets.iter(),
            };

            // set (hashset i.e. non-repeating) of lines (line indices) from all matches across
            // selected pattern. The length of this set is the number of unique lines matched.
            let mut matched_lines_set = HashSet::<usize>::new();

            trace!(?line_limits, lines=?lines.iter().map(|line| {
                std::str::from_utf8(line).unwrap_or_else(|_| "<error converting line to string>")
            }).collect::<Vec<&str>>(), "line limits and lines");

            for pattern_set in match_pattern_sets_iter {
                if !self.pattern_monikers.contains_key(pattern_set) {
                    if log_pattern_set_missing_error_messages.contains(pattern_set) {
                        continue;
                    }
                    error!(%pattern_set, "config provided does not contain pattern_set. \
                        skipping matching for pattern set. \
                        This message will be logged only once per pattern_set");
                    log_pattern_set_missing_error_messages.insert(pattern_set.clone());
                    continue;
                }

                // these HAVE to succeed, as we've already checked for the existence of the pattern set
                let pattern_monikers = &self.pattern_monikers.get(pattern_set).unwrap();
                let pcre_pattern_matchers = &self.pcre_pattern_matchers.get(pattern_set).unwrap();
                let hsdb = self.hyperscan_databases.get(pattern_set).unwrap();
                let hs_scratches_pool = hs_scratch_space_pools.get(pattern_set).unwrap();
                let hs_scratch = hs_scratches_pool.acquire().await;

                // the start offset of the next line that we want to see a pattern match in.
                // cuz we don't want to match the same line with the same pattern multiple times.
                // read the comments below for more info.
                let mut next_line_to_match_start_offset: Vec<usize> =
                    vec![0usize; pattern_monikers.len()];

                // all combinations of lines and patterns matched to those lines: [(pattern_id, line_index)]
                let mut pattern_line_tuples_to_match_with_pcre: Vec<(usize, usize)> = vec![];

                hsdb.scan(data_buffer, &hs_scratch, |id: u32, _, to: u64, _| {
                    let pattern_id = id as usize;
                    let to = to as usize; // `to` is the first byte past the match.
                    trace!(%to, %pattern_id, "hyperscan match. \
                        refer most recent 'line limits' for lines");

                    // we ensure that each line is scheduled for a PCRE match with a
                    // given pattern at most once, when you use patterns like '*', 
                    // overlapping matches can be returned with multiple calls 
                    // with the `to` value being in the same line (for the same pattern).
                    // THEREFORE, we need `to` to be greater than the previous
                    // line's end offset for a pattern. We also don't want zero-length
                    // match, so we also ignore where `to` is just the start of nextline.
                    // 
                    // MAIN POINT: we essentially use hyperscan to detect WHETHER a 
                    // particular log line (ending with '\n') matches a pattern. Once
                    // we know that, we use PCRE to extract the data from the line.
                    if to == 0 || to <= next_line_to_match_start_offset[pattern_id] {
                        // we already matched the line with this pattern, so continue
                        return hyperscan::prelude::Matching::Continue;
                    }

                    // which line of text did hyperscan find a match in?
                    // we'll remember this line along with the pattern id, for PCRE matching
                    let line_index = match line_limits
                        .iter()
                        // if to==start, it means prev line match, so ignore
                        // if to==end, it is same as start of next line, means current line match
                        .position(|(start, end)| *start < to && to <= *end) {
                        Some(line_index) => line_index,
                        None => {
                            let lines_strings = lines.iter().map(|line| {
                                std::str::from_utf8(line).unwrap_or_else(|_| {
                                    "<error converting line to string>"
                                })
                            }).collect::<Vec<&str>>();
                            error!(%to, %pattern_id, ?line_limits, ?lines_strings,
                                "internal error: match offset not in any line bounds (contact dev team)");
                            return hyperscan::prelude::Matching::Continue;
                        }
                    };

                    // for any given line, a pattern should match at most once.
                    // next_line_to_match_start_offset = upper limit of line_limits of prev line
                    next_line_to_match_start_offset[pattern_id] = line_limits[line_index].1;

                    pattern_line_tuples_to_match_with_pcre.push((pattern_id, line_index));
                    hyperscan::prelude::Matching::Continue
                })
                    .expect("Error scanning hyperscan database");
                trace!(
                    ?pattern_line_tuples_to_match_with_pcre,
                    "pattern-line tuples to match with PCRE"
                );

                // collect all the lines that matched with a pattern, and put them into the set
                matched_lines_set.extend(
                    pattern_line_tuples_to_match_with_pcre
                        .iter()
                        .map(|(_, line_index)| line_index),
                );

                // INFO: we tried to parallelize this by launching each (pattern, line) tuple
                //       into a separate task, but the overhead of parallelism (like launching
                //       of tasks) was too high. Exact same issue when parallelizing with rayon
                let mut captured_data: HashMap<MatchPatternMoniker, Vec<CapturedGroupValues>> =
                    HashMap::new();
                // the length of all the sub-strings captured by all regex capture groups from all the lines
                let mut captured_len = 0u64;
                for (hs_pattern_id, line_index) in pattern_line_tuples_to_match_with_pcre {
                    let pcre_pattern_matcher = &pcre_pattern_matchers[hs_pattern_id];
                    let line = lines_chunk.line(line_index);

                    let mut captured_group_values: CapturedGroupValues = vec![];
                    // we ignore all returned error right now, as they are not fatal, and are logged
                    if let Ok(line_captured_len) = pcre_pattern_matcher
                        .match_line_and_insert_captured_values(line, &mut captured_group_values)
                    {
                        captured_len += line_captured_len;
                        let pattern = pattern_monikers[hs_pattern_id].clone();
                        let captured_data_entry =
                            captured_data.entry(pattern).or_insert_with(Vec::new);
                        captured_data_entry.push(captured_group_values);
                    }
                }
                total_captured_values_len.fetch_add(captured_len, Ordering::Relaxed);

                let captured_data = Arc::new(captured_data);
                // patterns_set_writers_vecs should always have an entry for pattern_set (invariant)
                for writer in patterns_set_writers_vecs.get(pattern_set).unwrap() {
                    let Ok(_) = writer
                        .send(GenericWriterMessage {
                            match_pattern_schemas: self
                                .match_pattern_schemas
                                .get(pattern_set)
                                .unwrap()
                                .clone(),
                            captured_data: captured_data.clone(),
                            metadata_origin: metadata_origin.clone(),
                        })
                        .await
                    else {
                        //TODO: add info about which writer.
                        // we set this to trace, as this can easily bloat logs,
                        // and we've anyway issued a warning when writer closes.
                        trace!(%pattern_set, "error sending captured data to a writer for pattern_set");
                        continue;
                    };
                }
            }

            // updating all metrics values for this chunk //

            lines_processed_counter.absolute(total_lines_ingested.load(Ordering::Relaxed) as u64);

            let unique_lines_matched_counter_inc_value = matched_lines_set.len() as u64;
            total_unique_lines_matched
                .fetch_add(unique_lines_matched_counter_inc_value, Ordering::Relaxed);
            unique_lines_matched_counter.increment(unique_lines_matched_counter_inc_value);

            let total_unique_lines_matched_ratio = total_unique_lines_matched
                .load(Ordering::Relaxed) as f64
                / total_lines_ingested.load(Ordering::Relaxed) as f64;
            let unique_lines_matched_percentage_gauge_value =
                (total_unique_lines_matched_ratio * 100f64 /* for % */ * 10000f64/* round to 4 decimal places */)
                .round() / 10000f64 /* round to 4 decimal places */;
            unique_lines_matched_percentage_gauge.set(unique_lines_matched_percentage_gauge_value);

            total_bytes_input_counter.absolute(total_bytes_ingested.load(Ordering::Relaxed));
            total_bytes_output_counter.absolute(total_captured_values_len.load(Ordering::Relaxed));

            let io_ratio = total_captured_values_len.load(Ordering::Relaxed) as f64
                / total_bytes_ingested.load(Ordering::Relaxed) as f64;
            let io_ratio_percentage_gauge_value =
                (io_ratio * 100f64 /* for % */ * 10000f64/* round to 4 decimal places */)
                .round() / 10000f64/* round to 4 decimal places */;
            io_ratio_percentage_gauge.set(io_ratio_percentage_gauge_value);
        };

        // a pool of tokens that can be used to control the number of concurrent "match" tasks
        let concurrent_match_tasks_pool =
            Pool::from_copy(self.max_concurrent_match_tasks as usize, ());

        // tasks are spawned within this scope, since the match_task closure uses captured variables
        // that live only as long as this function
        let mut match_tasks_set =
            unsafe { async_scoped::Scope::create(async_scoped::spawner::use_tokio::Tokio) };

        info!(%self.max_concurrent_match_tasks, "matching...");
        while let Some(GenericMatcherMessage {
            match_with_pattern_sets,
            lines_chunk,
            metadata_origin,
            ..
        }) = message_receiver.recv().await
        {
            let task_token = concurrent_match_tasks_pool.acquire().await;
            match_tasks_set.spawn(match_task_func(
                lines_chunk,
                match_with_pattern_sets,
                metadata_origin,
                task_token,
            ));
        }
        info!("all inputs have stopped feeding. finishing up matching...");
        match_tasks_set.collect().await;
        info!("matcher service is stopping");

        let total_unique_lines_matched_ratio = total_unique_lines_matched.load(Ordering::Relaxed)
            as f64
            / total_lines_ingested.load(Ordering::Relaxed) as f64;
        let unique_lines_matched_percentage_gauge_value =
            (total_unique_lines_matched_ratio * 100f64 /* for % */ * 10000f64/* round to 4 decimal places */)
            .round() / 10000f64 /* round to 4 decimal places */;

        let io_ratio = total_captured_values_len.load(Ordering::Relaxed) as f64
            / total_bytes_ingested.load(Ordering::Relaxed) as f64;
        let io_ratio_percentage_gauge_value =
            (io_ratio * 100f64 /* for % */ * 10000f64/* round to 4 decimal places */)
            .round() / 10000f64/* round to 4 decimal places */;

        info!(
            lines_ingested = total_lines_ingested.load(Ordering::Relaxed),
            matches = total_unique_lines_matched.load(Ordering::Relaxed),
            match_percentage = unique_lines_matched_percentage_gauge_value,
            total_bytes_input = total_bytes_ingested.load(Ordering::Relaxed),
            total_bytes_output = total_captured_values_len.load(Ordering::Relaxed),
            io_ratio = io_ratio_percentage_gauge_value,
            "matcher ingestion statistics: 'match percentage' - no of lines that match 1 or \
            more patterns; 'total_bytes_input' - total bytes sent to QQ; \
            'total_bytes_output' - sum of length of captured values; \
            'io_ratio' is ratio of bytes output to bytes input"
        );
    }
}

/// Calculate CRC32 checksum for patterns
///
/// NOTE: we choose BTreeMap here, as we want to maintain order
pub fn crc32_checksum_for_patterns(
    pcre_pattern_matchers: &BTreeMap<MatchPatternMoniker, PCREPatternMatcher>,
    seed: &str,
) -> u32 {
    // WARNING: the checksum generated MUST embody all of the data fed into
    // hyperscan in order to generate the database, which also includes the
    // order of things.
    // For now, this includes:
    // 1. The regexes
    // 2. The order (id) of regexes (determines id of the pattern in the HS DB)
    // 3. A random value that will ensure we don't use previous DB, for some reason.
    //    We can just use QQ version for this, and bump it up on changes like:
    //    a. hyperscan version change
    //    b. PCRE2 version change
    //    c. changes in hyperscan flags
    //    d. any other changes that may affect the hyperscan database

    let mut crc32checksum = crc32c::crc32c(b"");
    for (pattern_id, (_, pattern_matcher)) in pcre_pattern_matchers.iter().enumerate() {
        // pattern_id should be part of the checksum, as following is possible:
        // - one or more patterns fail to compile with PCRE
        // - the order of patterns that fail to compile with PCRE and the ones
        //   that do compile changes
        // - this results in same checksum, as the order of successful patterns
        //   remains the same, BUT the id provided to hyperscan changes
        // - so id matters
        crc32checksum = crc32c::crc32c_append(crc32checksum, &pattern_id.to_le_bytes());
        crc32checksum = crc32c::crc32c_append(
            crc32checksum,
            pattern_matcher.pcre_regex.as_str().as_bytes(),
        );
    }
    crc32checksum = crc32c::crc32c_append(crc32checksum, seed.as_bytes());
    crc32checksum
}
