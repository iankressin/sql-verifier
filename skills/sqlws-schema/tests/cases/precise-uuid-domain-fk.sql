-- @law not_null(email)
SELECT c.email FROM referrals r LEFT JOIN customers c ON c.id = r.referrer WHERE r.referrer IS NOT NULL;
