-- job_run_cleanup: job_run rows older than its retention_day deleted (at least a day: no run lasts that long).
DELETE FROM job_run WHERE created_at < now() - make_interval(days => :retention_day)
