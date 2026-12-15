-- Metric history. Each sample is added to three resolutions at once (1 min, 10 min, 1 h)
-- as a running sum and count, so older data is averaged without a separate rollup job.
CREATE TABLE metric_samples (
    series     TEXT    NOT NULL,
    resolution INTEGER NOT NULL,
    bucket     INTEGER NOT NULL,
    sum        REAL    NOT NULL,
    count      INTEGER NOT NULL,
    PRIMARY KEY (series, resolution, bucket)
) WITHOUT ROWID;

CREATE INDEX metric_samples_by_time ON metric_samples (resolution, bucket);
