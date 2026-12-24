# What it found on two public datasets

Both datasets are public and both are reported here as statistics only. Nothing on this page singles out a
record, and I did not look anyone up. The point is to show what the numbers look like on real data, not to
re-identify anybody.

## UCI Adult

32,561 rows extracted from the 1994 US Census Current Population Survey. It is the standard benchmark for this
field, which is why it is here. `adult.data` from <https://archive.ics.uci.edu/dataset/2/adult>, with a header
row added.

| Quasi-identifiers | Unique rows | In groups below 5 | k |
|---|---|---|---|
| All 14 non-label columns | 99.8% | >99.99% | 1 |
| 13, leaving out the survey weight `fnlwgt` | 80.5% | 95.5% | 1 |
| 8: age, sex, race, marital status, education, country, workclass, occupation | 47.5% | 73.4% | 1 |
| 6: age, education, occupation, relationship, sex, country | 31.2% | | 1 |
| 4: age, sex, race, marital status | 1.73% | | 1 |

- **`fnlwgt` is the worst column and it is not about the person at all.** It is a survey weight with 21,648
  distinct values. Alone it makes 47.1% of rows unique, and paired with any one of at least ten other columns it passes
  50%. Weights, timestamps and sequence numbers are the usual way a "de-identified" file stays linkable: they
  are not personal, so nobody thinks to remove them.
- **Without it, no set of four columns makes half the rows unique.** The best is age, education, occupation
  and hours per week at 35.6%. The risk in this file is spread across many weak columns.
- **Income is disclosed by group membership.** On the eight-column set, 78.7% of rows sit in a group where
  every member has the same income bracket; 10,141 of those rows are in groups of two or more, where
  k-anonymity would have called them protected.
- **As a sample.** The file is an extract of a survey of a country, so the population reading is the relevant
  one. Read as a 0.1% sample, the eight columns give an estimated population uniqueness of 6.7% (Pitman) to
  23% (Zayatz). The estimators disagree by a factor of three, and [validation.md](validation.md) explains why
  I would not lean on either at that fraction.
- **Reaching k = 5** on age, sex, race, marital status, education and country: ten-year age bands, drop
  education, merge rare races and countries, and remove 564 rows (1.73%). Proven the cheapest plan among the
  generalisations considered, after 1,777 of 4,536 combinations. Note that `education_num` is education under
  another name; dropping one and keeping the other achieves nothing. The tool does not detect that, and you
  have to list both.

## City of Vancouver 3-1-1 service requests

1,357,132 requests to the city's service line, 13 columns. Dataset `3-1-1-service-requests` from
<https://opendata.vancouver.ca/explore/dataset/3-1-1-service-requests/>, downloaded 24 December 2026.
Contains information licensed under the
[Open Government Licence - Vancouver](https://opendata.vancouver.ca/pages/licence/).

A row here is a request, not a person. "Unique" means a request can be told apart from every other request.
That matters to a person only where a request maps to one: somebody rang about a noise complaint, an abandoned
vehicle, a missed collection, from an address, at a time.

The audit took 3.0 seconds and 0.8 GB.

- **The city has already done the main thing.** `address` is empty for 894,628 rows (66%) and the coordinates
  for 897,113. Where an address is present it has 96,899 distinct values with only 2.5% of rows unique on it,
  which is what block-level addresses look like. The tool flags the column by its name as a possible
  identifier and, because its values are not mostly distinct, does not treat it as a direct one.
- **The timestamp is the identifying column.** `service_request_open_timestamp` is recorded to the second:
  1,230,521 distinct values, and 83.1% of rows unique on that column alone. `last_modified_timestamp` alone
  gives 58.5%. On every column together, 99.7% of rows are unique.
- **What that means.** Anyone who knows when a request was made, to within a second, can find its row and
  read its type, its outcome and its block. Who knows that? The person who made it, the call-taker, and anyone
  who was told "I rang the city about it just now". Whether that is a risk depends on the request type. It is
  not a risk the address masking addresses.
- **Measured, coarsening the timestamp does most of the work.** On request type, opening time, address and
  local area together (98.9% unique):

  | Opening time kept to | Unique rows | In groups below 5 |
  |---|---|---|
  | the second | 98.9% | >99.99% |
  | the minute | 97.5% | 99.98% |
  | the hour | 74.9% | 93.8% |
  | the day | 48.9% | 69.7% |
  | the month | 30.0% | 39.0% |
  | the year | 21.9% | 30.7% |
  | dropped | 15.9% | 26.4% |

  Even with the time dropped, a sixth of requests are unique on type, block and area. Those are the rare
  request types at addresses with few requests.
- **Reaching k = 5** on those four columns: opening time to the year, the 96,899 addresses merged down to
  those with at least 1,000 requests, rare request types merged, and 6,186 rows (0.46%) removed. That is a
  heavy loss, and it says k = 5 on block-level location and time together is the wrong target for this data.
  A release as counts by area, type and week would keep more and promise more.
- **The detector made a mistake here, which I fixed.** The first run flagged `service_request_type` as free
  text, because its 255 labels are long. Long values that repeat are categories. The rule now requires that
  most values be distinct.

I draw no conclusion about whether this dataset should be published as it is. The city has made a
judgement about usefulness and risk, and has more context than I do. The measurements show where the
identifying power sits.
