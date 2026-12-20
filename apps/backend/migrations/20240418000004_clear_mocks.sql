-- Seed permissions without deleting existing tasks, usage or audit history.
INSERT INTO agents (id, display_name, role, enabled, scope_profile) VALUES
('director', 'Director', 'director', true, '{"allow_task_create": true, "allow_mission_close": true, "allow_council_finalize": true}'),
('contractor', 'Contractor', 'contractor', true, '{"allow_task_create": true}'),
('architect', 'Architect', 'architect', true, '{"allow_council_propose": true}'),
('senior-engineer', 'Senior Engineer', 'senior-engineer', true, '{"allow_task_claim": true}'),
('junior-engineer', 'Junior Engineer', 'junior-engineer', true, '{"allow_task_claim": true}'),
('intern', 'Intern', 'intern', true, '{"allow_task_claim": true}')
ON CONFLICT (id) DO UPDATE SET
    scope_profile = EXCLUDED.scope_profile;
