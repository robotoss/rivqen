/* SPDX-License-Identifier: Apache-2.0 */
/* SPDX-FileCopyrightText: The Rivqen Authors */
/* Fixture of tools/ffi-android/lib/test.sh: a header in the form of
 * crates/rivqen-ffi/include/rivqen_stream.h. A comment names rq_not_a_function(x); */
#define RQ_FIXTURE_OK (0)
typedef struct RqFixture RqFixture;
/* Reads. */
int32_t rq_fixture_read(const RqFixture *registry, uint64_t handle, uint8_t *buf, size_t cap, size_t *out_len);
/* Closes. */
int32_t rq_fixture_close(const RqFixture *registry, uint64_t handle);
